//! The stores the host keeps: artifacts, uploads and replay.

use async_trait::async_trait;
use norte_code_core::uploads::ArtifactRef;

use raep_types::{Envelope, TurnId};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

#[allow(clippy::wildcard_imports)]
use super::*;

/// Durable storage for client-uploaded artifacts.
#[async_trait]
pub trait ArtifactStore: Send + Sync {
    /// Stores bytes and returns their opaque reference.
    async fn put(&self, mime_type: &str, bytes: &[u8]) -> Result<ArtifactRef, HostError>;

    /// Reads an uploaded artifact by its content-addressed identifier.
    async fn get(&self, id: &str) -> Result<Vec<u8>, HostError>;
}

/// Blob-backed artifact storage for the RAEP server.
pub struct BlobArtifactStore {
    blobs: Arc<dyn norte::BlobStore>,
}

impl BlobArtifactStore {
    /// Creates an artifact adapter over Norte's content-addressed blob store.
    #[must_use]
    pub fn new(blobs: Arc<dyn norte::BlobStore>) -> Self {
        Self { blobs }
    }
}

#[async_trait]
impl ArtifactStore for BlobArtifactStore {
    async fn put(&self, mime_type: &str, bytes: &[u8]) -> Result<ArtifactRef, HostError> {
        let id = self
            .blobs
            .put(bytes)
            .await
            .map_err(|error| HostError::Artifact(ArtifactError::Storage(Box::new(error))))?;
        Ok(ArtifactRef {
            id: id.to_string(),
            mime_type: mime_type.to_owned(),
            bytes: bytes.len() as u64,
        })
    }

    async fn get(&self, id: &str) -> Result<Vec<u8>, HostError> {
        let id = id
            .parse()
            .map_err(|_| HostError::Artifact(ArtifactError::InvalidId { what: "artifact" }))?;
        self.blobs
            .get(id)
            .await
            .map_err(|error| HostError::Artifact(ArtifactError::Storage(Box::new(error))))
    }
}

#[derive(Default)]
pub(super) struct ProtocolJournal {
    /// Sessions requiring a durable recovery barrier before publishing a later frame.
    pub(super) publication_gaps: HashSet<String>,
    pub(super) sequences: super::bounded_map::BoundedMap<String, u64>,
    /// The answer of every request id already run, and the ones running now.
    pub(super) requests: RequestCache,
    /// Protocol reservations, queued inputs and client-visible turn identities.
    pub(super) turns: super::turn_book::TurnBook,
    pub(super) queue_wakes: super::request_cache::Claims<String>,
    pub(super) turn_request_fingerprints: HashMap<(String, TurnId), String>,
    pub(super) turn_request_frames: HashMap<(String, TurnId), Envelope<Value>>,
    pub(super) turn_request_order: VecDeque<(String, TurnId)>,
}

/// Authorization and principal-scoped creation claims. Not passed to replay writers.
#[derive(Default)]
pub(super) struct PrincipalDirectory {
    pub(super) session_owners: HashMap<String, String>,
    pub(super) owner_claims: super::request_cache::Claims<String>,
    pub(super) artifact_owners: HashSet<(String, String)>,
    pub(super) session_create_keys: HashMap<String, String>,
    pub(super) session_create_order: VecDeque<String>,
    /// Keys whose creation is running, with what a duplicate waits on.
    pub(super) session_create_pending: super::request_cache::Claims<String>,
}

/// Short-lived import/export previews, isolated from protocol admission.
#[derive(Default)]
pub(super) struct BundleTransfers {
    pub(super) exports: HashMap<String, StoredExport>,
    pub(super) imports: HashMap<String, StoredImport>,
}

#[derive(Clone)]
pub(crate) struct QueuedTurn {
    pub(super) turn_id: TurnId,
    pub(super) text: String,
    pub(super) attachments: Vec<norte_code_wire::Attachment>,
    pub(super) reasoning: Option<norte_code_wire::Reasoning>,
    pub(super) metadata: Option<Value>,
    pub(super) output: Vec<raep_types::Modality>,
    /// `USER_INPUT.response_format` (RFC 12.6), validated for shape in
    /// `validate_user_input` and carried to the service as
    /// `SendMessage.response_format`. `None` is `{type: "text"}`.
    pub(super) response_format: Option<norte_code_wire::ResponseFormat>,
    /// `USER_INPUT.replaces_turn_id` (RFC 18.2): `SESSION_REWIND` to that
    /// turn with `inclusive: true`, `cancel_pending: false`, then run this
    /// input as a new turn, in one step. `queue_policy` does not apply.
    pub(super) replaces_turn_id: Option<String>,
}

pub(super) struct CachedRequest {
    pub(super) fingerprint: String,
    pub(super) response: Option<Vec<Envelope<Value>>>,
}

pub(super) struct StoredExport {
    pub(super) path: PathBuf,
    pub(super) owner: Option<String>,
    pub(super) expires_at: i64,
}

pub(super) struct StoredImport {
    pub(super) path: PathBuf,
    pub(super) owner: String,
    pub(super) expires_at: i64,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct StoredImportPayload {
    pub(super) manifest: crate::bundle::BundleManifest,
    pub(super) usage_total: Option<norte_code_wire::usage::UsageTotal>,
    pub(super) history: Vec<norte_code_agent::service::ImportedHistoryItem>,
    pub(super) title: Option<String>,
}

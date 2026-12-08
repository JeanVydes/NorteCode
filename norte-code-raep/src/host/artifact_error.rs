//! The errors of storing, indexing and serving artifacts.

use thiserror::Error;

/// Why an artifact, upload or export could not be stored or resolved.
#[derive(Debug, Error)]
pub enum ArtifactError {
    /// The artifact layer was asked for something that is not configured.
    #[error("{what} storage is disabled")]
    Disabled {
        /// Which store is missing, as the host names it.
        what: &'static str,
    },
    /// The artifact is larger than the configured limit.
    #[error("{what} exceeds {limit} byte limit")]
    TooLarge {
        /// Whether it was an artifact, an upload or an output.
        what: &'static str,
        /// The configured limit in bytes.
        limit: usize,
    },
    /// The upload has no bytes.
    #[error("upload must not be empty")]
    EmptyUpload,
    /// An id names nothing that is stored.
    #[error("{what} not found")]
    NotFound {
        /// What was looked up: a session, an upload, an artifact, an export.
        what: &'static str,
    },
    /// An id is not one this build can parse.
    #[error("invalid {what} id")]
    InvalidId {
        /// Which id it was.
        what: &'static str,
    },
    /// The media type is not one the host accepts.
    #[error("{0}")]
    UnsupportedMedia(String),
    /// Generated media has no size the host can serve.
    #[error("generated media must be between 1 and {limit} bytes")]
    EmptyMedia {
        /// The configured output limit.
        limit: usize,
    },
    /// The media kind has no way to be stored.
    #[error("unsupported media kind: {0:?}")]
    UnsupportedKind(norte_code_wire::MediaKind),
    /// A blob the record names is not in the store.
    #[error("{0}")]
    MissingBlob(String),
    /// A cleanup task failed.
    #[error("{task} cleanup failed: {source}")]
    Cleanup {
        /// Which cleanup ran.
        task: &'static str,
        /// The underlying failure.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// The storage backend failed.
    #[error("artifact storage failed: {0}")]
    Storage(#[source] Box<dyn std::error::Error + Send + Sync>),
}

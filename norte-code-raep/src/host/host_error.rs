//! The errors the host raises while translating or executing a frame.

use thiserror::Error;

/// Errors raised while translating or executing a RAEP frame.
#[derive(Debug, Error)]
pub enum HostError {
    /// The authenticated principal lacks the required host capability.
    #[error("not authorized for this operation")]
    Forbidden,
    /// The frame is invalid or cannot be used in the current connection state.
    #[error("invalid frame: {0}")]
    InvalidFrame(String),
    /// The client sent a frame type this host does not implement.
    #[error("unknown frame type: {0}")]
    UnknownType(String),
    /// A frame id or turn id was reused for a different request.
    #[error("idempotency conflict: {0}")]
    IdempotencyConflict(String),
    /// The mutation completed, but its response exceeded the reply-cache limit.
    #[error("request already completed; its response was too large to retain")]
    ResponseNotRetained,
    /// A turn was requested while the session was occupied under reject policy.
    #[error("session is busy")]
    SessionBusy,
    /// A cancellation targeted a turn that is not active.
    #[error("turn is not active")]
    TurnNotActive,
    /// The Norte Code service rejected a request before streaming it.
    #[error("service request failed: {0}")]
    Service(#[source] ServiceFailure),
    /// Replay is unavailable for the requested sequence.
    #[error("replay unavailable: {0}")]
    Replay(String),
    /// A frame could not be serialized.
    #[error("serialization failed: {0}")]
    Serialization(#[from] serde_json::Error),
    /// The durable replay journal could not be read or written.
    #[error("replay journal failed: {0}")]
    ReplayJournal(String),
    /// An upload or artifact could not be stored or resolved.
    #[error(transparent)]
    Artifact(#[from] crate::host::ArtifactError),
    /// Upload metadata storage failed.
    #[error(transparent)]
    Upload(#[from] norte_code_core::uploads::UploadError),
    /// The session named by the frame does not exist.
    #[error("session not found")]
    SessionNotFound,
    /// The job named by the frame does not exist.
    #[error("JOB_NOT_FOUND")]
    JobNotFound,
    /// The job exists but is not running, so it cannot be cancelled.
    #[error("JOB_NOT_RUNNING")]
    JobNotRunning,
    /// The job's retained output is gone.
    #[error("JOB_OUTPUT_EXPIRED")]
    JobOutputExpired,
    /// The imported bundle preview is gone or not this principal's.
    #[error("IMPORT_NOT_FOUND")]
    ImportNotFound,
    /// The frame speaks a wire version this build does not.
    #[error("unsupported RAEP wire version")]
    UnsupportedVersion,
    /// Another client controls the session, or it is busy with a turn.
    #[error("SESSION_BUSY: {0}")]
    Busy(String),
}

/// Why the service refused a request.
///
/// The original error is kept as the source so a log still carries the cause,
/// and the message it renders is the one the host already reports.
#[derive(Debug, Error)]
#[error("{message}")]
pub struct ServiceFailure {
    message: String,
    #[source]
    source: Option<Box<dyn std::error::Error + Send + Sync>>,
}

impl ServiceFailure {
    /// What the failure says, as the host reports it.
    #[must_use]
    pub fn message_text(&self) -> &str {
        &self.message
    }

    /// A failure with no typed cause behind it.
    #[must_use]
    pub fn message(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            source: None,
        }
    }

    /// A failure caused by another error.
    pub fn caused_by<E>(error: E) -> Self
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        Self {
            message: error.to_string(),
            source: Some(Box::new(error)),
        }
    }
}

impl From<norte_code_agent::ServiceError> for ServiceFailure {
    fn from(error: norte_code_agent::ServiceError) -> Self {
        Self {
            message: error.to_string(),
            source: Some(Box::new(error)),
        }
    }
}

impl From<norte::Error> for ServiceFailure {
    fn from(error: norte::Error) -> Self {
        Self {
            message: error.to_string(),
            source: Some(Box::new(error)),
        }
    }
}

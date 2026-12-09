//! The service's error type.

use norte_code_config::ConfigError;

/// A failure in the service or in building its providers.
#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    /// The configuration could not be loaded or a key resolved.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// A provider key could not be stored.
    #[error(transparent)]
    Secret(#[from] norte_code_config::keys::KeyStoreError),
    /// The catalogue could not be loaded or written.
    #[error(transparent)]
    Catalog(#[from] norte_code_core::catalog::CatalogError),
    /// No provider/model pair is available for this session.
    #[error(
        "no model is configured; choose one from the Models page or create a session with `/new`"
    )]
    NoModelConfigured,
    /// The provider is not one of the four this build knows.
    #[error("unknown provider `{0}`")]
    UnknownProvider(String),
    /// The provider is known but the catalogue does not list the model.
    #[error("the catalogue does not list `{provider}/{model}`")]
    UnknownModel {
        /// The provider id.
        provider: String,
        /// The model id.
        model: String,
    },
    /// The engine failed.
    #[error(transparent)]
    Norte(#[from] norte::Error),
    /// Conversation state could not be read or committed.
    #[error(transparent)]
    Store(#[from] norte_code_core::store::StoreError),
    /// Session data could not be removed from the persistence store.
    #[error("data cleanup failed: {source}")]
    DataCleanup {
        /// The underlying persistence failure.
        #[source]
        source: norte::Error,
    },
    /// The named session is not known.
    #[error("session `{0}` is not known")]
    UnknownSession(String),
    /// The session belongs to a profile that is unavailable in this runtime.
    #[error("agent profile `{0}` is unavailable")]
    UnknownProfile(String),
    /// A history operation could not resolve a terminal turn.
    #[error("history: {0}")]
    History(String),
    /// A name matched more than one session.
    ///
    /// The footer shows a session by a prefix of its id, so a client may send
    /// one; when two sessions share it the service says so instead of picking,
    /// because the wrong session is silent and the right one is not.
    #[error("`{prefix}` matches {} session(s): {}", .matches.len(), .matches.join(", "))]
    AmbiguousSession {
        /// The prefix the client sent.
        prefix: String,
        /// The ids it matches.
        matches: Vec<String>,
    },
    /// A reasoning setting is malformed or unsupported by the model.
    #[error("reasoning: {0}")]
    Reasoning(#[from] crate::ReasoningError),
    /// Plan state could not be read or written.
    #[error("plan: {0}")]
    Plan(#[from] crate::PlanError),
    /// An approval rule could not be read or written.
    #[error("approval: {0}")]
    Approval(String),
    /// Host telemetry could not be read.
    #[error("telemetry: {0}")]
    Telemetry(String),
    /// Compaction could not produce a safe summary.
    #[error("compaction: {0}")]
    Compaction(String),
    /// A delegation operation could not be completed.
    #[error("delegation: {0}")]
    Delegation(String),
    /// The feature exists on the wire but is not built yet.
    #[error("not implemented yet: {0}")]
    Unsupported(&'static str),
    /// The session is already running a turn and the input policy forbids
    /// queueing another one.
    #[error("the session is busy: a turn is already running")]
    SessionBusy,
    /// The session's turn gate was closed: its owner is gone for good.
    #[error("the session can no longer admit a turn")]
    TurnGateClosed,
}

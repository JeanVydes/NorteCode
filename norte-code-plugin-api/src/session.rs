//! Narrow invocation ports. The caller never supplies a session, plugin, principal or storage key.
use crate::{HistoryWindowCursor, HistoryWindowReply, StateSnapshot, StateValue};

/// A failure that can be handled without inspecting host internals.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExtensionError {
    /// The operation was not granted to this invocation.
    #[error("operation not granted")]
    Denied,
    /// A previously live binding was retired.
    #[error("invocation retired")]
    Revoked,
    /// Another write has already advanced this namespace.
    #[error("state revision conflict (current {current})")]
    Conflict {
        /// Current revision, not a grant to a different namespace.
        current: u64,
    },
    /// An explicit size or resource bound was exceeded.
    #[error("extension limit exceeded")]
    TooLarge,
    /// The durable or session operation could not complete.
    #[error("operation unavailable")]
    Unavailable,
    /// The plugin supplied an invalid argument.
    #[error("invalid extension input")]
    Invalid,
    /// Dispatch may have run; manual reconciliation required, never an invitation to retry the effect.
    #[error("delivery outcome indeterminate; do not resend under a new ID")]
    Indeterminate,
}

impl From<norte_code_wire::plugin_state::StateValueError> for ExtensionError {
    fn from(_: norte_code_wire::plugin_state::StateValueError) -> Self {
        Self::TooLarge
    }
}

/// The bounded session change feed exposes lifecycle metadata, never raw events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObservationKind {
    /// Current session is idle.
    Idle,
    /// Current session is running a turn.
    Active,
    /// A durable settlement which alone does not establish success.
    Settled,
    /// A turn completed durably.
    Completed,
    /// A turn stopped.
    Stopped,
    /// The requested interval cannot be replayed; re-read authorized history.
    Gap,
    /// Nothing changed after the supplied sequence.
    Unchanged,
}

/// Latest lifecycle observation for this invocation's session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionObservation {
    /// Monotonic in this feed/epoch; not a replay or storage authorization.
    pub sequence: u64,
    /// Opaque turn identity, only when the host can establish it.
    pub turn_id: Option<raep_types::TurnId>,
    /// Kind of observation.
    pub kind: ObservationKind,
}

/// Host implementation freshly bound to the invoking principal, session and generation.
/// A reader cannot select another principal, namespace or session through these operations.
#[async_trait::async_trait]
pub trait SessionOperations: Send + Sync {
    /// Submit one operator-defined recipe without exposing prompt, tools or transport.
    /// Existing durable receipts do not reauthorize dispatch.
    ///
    /// # Errors
    /// Denied unless the host has bound the original supervising controller.
    async fn submit_fixed_recipe(
        &self,
        _recipe: &crate::supervision::RecipeId,
        _key: &crate::supervision::WorkKey,
    ) -> Result<crate::supervision::FixedReceipt, ExtensionError> {
        Err(ExtensionError::Denied)
    }
    /// Access supervision for this invocation when granted; never selects another parent.
    ///
    /// # Errors
    /// Denied when the invoking profile or generation has no such grant.
    fn supervised_jobs(&self) -> Result<&dyn crate::supervision::SupervisedJobs, ExtensionError> {
        Err(ExtensionError::Denied)
    }
    /// Access request projection only through a host-issued invocation port.
    ///
    /// # Errors
    /// Denied when the invocation has no projection authority.
    fn context_projection(
        &self,
    ) -> Result<&dyn crate::context_projection::ContextProjectionPort, ExtensionError> {
        Err(ExtensionError::Denied)
    }
    /// Read a bounded page from public logical history, never model-private continuity.
    async fn history(
        &self,
        cursor: Option<HistoryWindowCursor>,
        limit: u64,
    ) -> Result<HistoryWindowReply, ExtensionError>;
    /// Read a bounded lifecycle observation after a previously observed cursor.
    async fn observe(&self, after: Option<u64>) -> Result<SessionObservation, ExtensionError>;
    /// Read the invoking plugin's namespaced state.
    async fn state(&self) -> Result<StateSnapshot, ExtensionError>;
    /// Atomically replace only the expected state; stale or denied writes leave it intact.
    async fn compare_exchange(
        &self,
        expected: u64,
        value: StateValue,
    ) -> Result<StateSnapshot, ExtensionError>;
}

/// An independently authored command/action given only the current invocation's operations.
#[async_trait::async_trait]
pub trait SessionAction: Send + Sync {
    /// Execute using the capabilities the host actually granted, not ones selected by the plugin.
    async fn run(
        &self,
        arguments: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<String, ExtensionError>;

    /// Produce this invocation's response once, with an optional typed presentation.
    /// The default runs the text-only implementation exactly once.
    async fn present(
        &self,
        arguments: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<crate::ActionOutput, ExtensionError> {
        Ok(crate::ActionOutput {
            message: self.run(arguments, ops).await?,
            ..Default::default()
        })
    }
}

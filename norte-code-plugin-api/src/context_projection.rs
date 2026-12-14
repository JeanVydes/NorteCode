//! A request-only projection port. Reading history, holding a cursor, and writing
//! namespaced plugin state are not grants to inspect or transform model input.
use crate::{ExtensionError, HistoryItemPayload};
pub use norte_code_wire::context_projection::{
    ContextEdit, ContextPartId, ContextRevision, EditSetError, ProjectionEdits,
};
use std::collections::BTreeMap;

/// Bounded public projection of a specific host-prepared context. Hidden provider
/// continuity/auth, instructions and private tool arguments are not reported.
/// Source revision, visible rows and editable slots must describe one snapshot.
#[derive(Debug)]
pub struct ScopedContextSnapshot {
    /// Host revision to compare at activation. Not itself an access grant.
    pub source: ContextRevision,
    /// Current active checkpoint generation in the scoped namespace.
    pub active_revision: u64,
    /// Visible parts in chronological order, with stable nonempty IDs.
    pub items: Vec<HistoryItemPayload>,
    /// Visible item ID to actual prepared request slot. Omitted means not editable.
    /// Copies without proven origin have no entry, even if their text matches.
    pub editable: BTreeMap<String, ContextPartId>,
}

impl ScopedContextSnapshot {
    /// Refuse rather than silently dropping context beyond this many visible items.
    pub const MAX_ITEMS: usize = 128;
    /// Maximum total visible text bytes returned by this invocation.
    pub const MAX_VISIBLE_BYTES: usize = norte_code_wire::HISTORY_WINDOW_BYTES;
}

/// A candidate remains inert until the host atomically chooses it.
#[derive(Debug)]
pub struct ProjectionProposal {
    /// Exact snapshot used to prepare the proposal.
    pub source: ContextRevision,
    /// Competing activations at the same generation cannot both win.
    pub expected_active: u64,
    /// Changes to request slots, never commands against graph history.
    pub edits: ProjectionEdits,
}

/// Host-owned scoped read and activation. An implementation checks current
/// policy/principal/session/generation for each operation. It need not support
/// activation when a prepared slot cannot be mapped without heuristics.
#[async_trait::async_trait]
pub trait ContextProjectionPort: Send + Sync {
    /// Queue validation of an inert candidate; an accepted ID is not a ready checkpoint.
    /// # Errors
    /// Refuses missing grants, another candidate or exhausted host capacity.
    async fn prepare(
        &self,
        _proposal: ProjectionProposal,
    ) -> Result<norte::CallId, ExtensionError> {
        Err(ExtensionError::Denied)
    }
    /// Consume a ready candidate and revalidate it for activation. None means still preparing.
    /// # Errors
    /// Invalid, stale, cancelled, expired or unauthorized candidates do not write.
    async fn apply_prepared(&self, _ticket: norte::CallId) -> Result<Option<u64>, ExtensionError> {
        Err(ExtensionError::Denied)
    }
    /// Discard an in-flight or ready candidate under the same owner's current grant.
    /// # Errors
    /// Refuses unknown or unauthorized tickets without affecting any other candidate.
    async fn cancel_prepared(&self, _ticket: norte::CallId) -> Result<(), ExtensionError> {
        Err(ExtensionError::Denied)
    }

    /// Return one authorized, bounded snapshot, or an explicit error if unavailable.
    async fn snapshot(&self) -> Result<ScopedContextSnapshot, ExtensionError>;
    /// Under session admission, revalidate source and expected active revision, grant,
    /// protected slots and budgets. Persist before exposure; failure changes nothing.
    async fn activate(&self, proposal: ProjectionProposal) -> Result<u64, ExtensionError>;
}

/// Named strategy point shared by third-party and bundled context policies.
pub const AUTOMATIC_CONTEXT: &str = "context.automatic";

/// Provider-reported usage of the most recent inference and operator limits.
/// Unknown input/output usage is never substituted with a byte-based token estimate.
#[derive(Clone, Copy, Debug)]
pub struct ContextPressure {
    /// Last reported input and output tokens together when both are known.
    pub reported_tokens: Option<u64>,
    /// Host-selected model window, if known.
    pub max_context: Option<u64>,
    /// Configured fraction of the model window at which policy may reduce context.
    pub threshold: f64,
    /// Minimum number of recent messages protected by the host for automatic
    /// projection. The host excludes slots in this suffix from the editable
    /// map before calling the strategy. Count messages on the active graph
    /// path, not visible items or distinct turns. A strategy may retain more.
    pub keep_recent: usize,
}

/// A request-bound strategy contributes only scoped coordinates; it cannot persist,
/// write canonical history, invoke a model, or bypass grants and final validation.
pub trait ContextStrategy: Send + Sync {
    /// Cheap metadata-only preflight. Skipping must not expose transcript contents.
    fn needed(&self, pressure: ContextPressure) -> bool;
    /// Select accepted visible slots, or leave the outgoing context alone.
    fn project(
        &self,
        pressure: ContextPressure,
        snapshot: &ScopedContextSnapshot,
    ) -> Option<ProjectionEdits>;
}

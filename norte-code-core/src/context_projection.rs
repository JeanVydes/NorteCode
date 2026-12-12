//! A request-only checkpoint. Neither import nor fork transfers this record,
//! and its persisted identifiers do not confer a grant on reopen.
use norte::{NodeId, SessionId};
use norte_code_wire::{PluginId, context_projection::ProjectionEdits};
use serde::{Deserialize, Serialize};

/// The current effective context strategy for one logical session. Replacing it
/// advances one CAS sequence. The proposal payload is kept exactly here, not
/// copied into the plugin's private state or the canonical message graph.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActiveProjection {
    /// Last successful activation, monotonic across competing contributors.
    pub revision: u64,
    /// Chosen strategy owner, never an authorization token.
    pub owner: PluginId,
    /// Source conversation and immutable prefix. New append-only turns may
    /// reuse the prefix; forks, rewinds and compactions cannot borrow its edits.
    pub graph: SessionId,
    /// End of the proven source prefix.
    pub head: NodeId,
    /// The one persisted copy of the validated replacement texts.
    pub edits: ProjectionEdits,
}

//! Typed request-projection coordinates and bounded changes. These values never
//! confer authority and never identify a persisted transcript row by its text.
use norte::{Digest, NodeId};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// An opaque host-computed revision of the invocation's source and execution policy.
/// Two equal digests are not permission to access either invocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContextRevision(pub Digest);

/// One projected slot with proven origin in the prepared request. This index is
/// the host's original part position, not the ordinal of a visible transcript item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextPartId {
    /// Immutable origin node. Its presence in this session must be checked at use.
    pub node: NodeId,
    /// Original part index within that node.
    pub part: u32,
}

/// Replace only the visible UTF-8 value of an approved, editable request slot.
/// The host retains its role, tool envelope, correlation, and canonical history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextEdit {
    /// Exact slot chosen from the authorized snapshot.
    pub target: ContextPartId,
    /// Untrusted replacement text. It has no effect unless activated by the host.
    pub replacement: String,
}

/// Bounded edits shared by the in-process API and the durable active checkpoint.
/// Old state readers must never infer activity merely from a plugin state blob.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<ContextEdit>", into = "Vec<ContextEdit>")]
pub struct ProjectionEdits(Vec<ContextEdit>);

/// The edit set cannot be represented as one bounded, unambiguous operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditSetError {
    /// No edit or the same slot was submitted twice.
    Ambiguous,
    /// Number or combined UTF-8 byte size exceeds its limit.
    Limit,
}

impl std::fmt::Display for EditSetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ambiguous => f.write_str("empty or ambiguous context edits"),
            Self::Limit => f.write_str("context edit limit exceeded"),
        }
    }
}
impl std::error::Error for EditSetError {}

impl ProjectionEdits {
    /// Maximum edited slots per proposal.
    pub const MAX_EDITS: usize = 16;
    /// Maximum sum of replacement bytes, excluding fixed-size coordinates.
    pub const MAX_BYTES: usize = 16 * 1024;
    /// Edits in plugin-supplied order; every target occurs exactly once.
    #[must_use]
    pub fn as_slice(&self) -> &[ContextEdit] {
        &self.0
    }
}

impl TryFrom<Vec<ContextEdit>> for ProjectionEdits {
    type Error = EditSetError;
    fn try_from(edits: Vec<ContextEdit>) -> Result<Self, Self::Error> {
        if edits.is_empty() {
            return Err(EditSetError::Ambiguous);
        }
        if edits.len() > Self::MAX_EDITS {
            return Err(EditSetError::Limit);
        }
        let mut seen = HashSet::new();
        let mut remaining = Self::MAX_BYTES;
        for e in &edits {
            if !seen.insert(e.target) {
                return Err(EditSetError::Ambiguous);
            }
            remaining = remaining
                .checked_sub(e.replacement.len())
                .ok_or(EditSetError::Limit)?;
        }
        Ok(Self(edits))
    }
}
impl From<ProjectionEdits> for Vec<ContextEdit> {
    fn from(value: ProjectionEdits) -> Self {
        value.0
    }
}

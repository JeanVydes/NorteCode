use crate::{CanonicalContextState, CanonicalTurnState};
/// A canonical `turn_state_changed` payload.
///
/// The host nests the state under its own field (`state: { state, phase }`),
/// so the row is decoded as that object and the two shapes are one here.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalTurnStateChanged {
    /// The `state` value.
    pub state: CanonicalTurnStateDetail,
    /// The `turn` value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u64>,
}

/// The lifecycle state and its associated turn details.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalTurnStateDetail {
    /// The `state` value.
    pub state: CanonicalTurnState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `phase` value.
    pub phase: Option<crate::Phase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `committed` value.
    pub committed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `reason` value.
    pub reason: Option<String>,
}

/// A canonical `context_update` payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct CanonicalContextUpdate {
    /// The `state` value.
    pub state: CanonicalContextState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `reason` value.
    pub reason: Option<crate::CompactionReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `compacted` value.
    pub compacted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `norte_session` value.
    pub norte_session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `summary` value.
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The `error` value.
    pub error: Option<String>,
}

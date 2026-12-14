//! The checkpointed result of a runtime turn.
use crate::types::{ErrorCode, Phase};
use serde::{Deserialize, Serialize};

/// The turn ended.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnFinished<Ordinal = u64> {
    /// The owner accepted cancellation, independent of any committed message.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancelled: bool,
    /// Non-cancellation failure, independent of whether any messages committed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorCode>,
    /// An explicit stop ordered by a policy interceptor, not a runtime error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_stop: Option<String>,
    /// The turn.
    pub turn: Ordinal,
    /// The session phase it ended in.
    pub phase: Phase,
    /// Whether the turn committed an assistant message.
    pub committed: bool,
    /// Whether the final text validated against the turn's
    /// `response_format`, when one was requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema_valid: Option<bool>,
}

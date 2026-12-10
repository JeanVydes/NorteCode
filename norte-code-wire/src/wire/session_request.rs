//! Session history, export and fork request bodies.

use super::*;

/// A `SESSION_COMPACT` body: how the removed history is replaced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionCompactRequest {
    /// How the removed history is replaced.
    #[serde(default = "default_compact_strategy")]
    pub strategy: CompactStrategy,
    /// How many of the most recent turns to keep verbatim, when stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_last_turns: Option<u32>,
    /// Guidance for the summary, when stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// Why compaction was requested.
    #[serde(default)]
    pub trigger: CompactTrigger,
}

/// A `JOB_LIST` body: which jobs to list, and how many.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobListRequest {
    /// Only jobs in these states, or every state when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Vec<crate::JobState>>,
    /// How many jobs to return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

/// A `HISTORY_GET` body.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryGetRequest {
    /// The page ends before this turn, when stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_turn_id: Option<String>,
    /// Target number of items. A host using turn cursors includes the entire boundary turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    /// Whether rewound items are included.
    #[serde(default)]
    pub include_rewound: bool,
}

/// A `SESSION_EXPORT` body.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportRequest {
    /// Which sections the bundle carries.
    #[serde(default)]
    pub include: ExportInclude,
    /// What to do when the session is busy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiesce: Option<ExportQuiesce>,
    /// How long to wait for an idle session, with `quiesce: wait`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_timeout_s: Option<u64>,
    /// The JWK an encrypted export is sealed to, when one was supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypt: Option<serde_json::Value>,
}

/// A `SESSION_FORK` body.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForkRequest {
    /// The fork source, when a client repeats it from the envelope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// A label for the copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The terminal turn to fork from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_turn_id: Option<String>,
    /// Whether the named turn is included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inclusive: Option<bool>,
    /// Whether usage counters are carried to the fork.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carry_usage: Option<bool>,
    /// The agent the fork runs on, when it is not the source's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// Which attachments the fork copies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include: Option<ForkInclude>,
}

/// A `SESSION_REWIND` body.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RewindRequest {
    /// The turn to rewind to.
    pub to_turn_id: String,
    /// Whether that turn itself is removed.
    #[serde(default)]
    pub inclusive: bool,
    /// Whether a pending turn is cancelled.
    #[serde(default)]
    pub cancel_pending: bool,
    /// What happens to the workspace files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<RewindWorkspace>,
}

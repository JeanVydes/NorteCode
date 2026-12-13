//! Durable session counters, settings and continuation state.
//!
//! Unversioned objects use the V1 field names and additive defaults. Counters
//! are cumulative contributions, not provider measurements: an omitted counter
//! contributes nothing; optional provider observations live in the request ledger.
//! A missing or null snapshot is distinct from a present snapshot of zero totals.
//! Invalid types or versions fail decoding without rewriting any storage.
use crate::{steered::Steered, tool_selection::ToolSelection};
use norte_code_wire::{ChildLifetime, MessageRole, Reasoning, ReplayedKind, SessionKey};
use std::collections::HashSet;

/// Durable format version. An absent tag denotes the original keyed object.
/// Unknown versions must not be reopened and overwritten by this reader.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum StatsVersion {
    /// Current counters and resume bookkeeping; keys are additive.
    #[default]
    #[serde(rename = "1")]
    V1,
}

/// Audit receipt for an explicitly activated prompt. The bytes remain in the
/// host blob store and are never included in this receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PromptRevision {
    /// Session-local, monotonically increasing transition number.
    pub sequence: u32,
    /// Host configuration revision reviewed by the caller.
    pub config_revision: u64,
    /// Last completed turn when the transition was made.
    pub after_turn: u64,
    /// Content-addressed prompt stored by this host.
    pub content: norte::BlobId,
}

/// Where a session gets its model. Legacy rows keep their recorded pair.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(from = "bool", into = "bool")]
pub enum ModelSelection {
    /// An explicit or pre-provenance provider and model pair.
    #[default]
    Pinned,
    /// Use the effective agent's current configured model.
    Profile,
}
impl From<bool> for ModelSelection {
    fn from(follows: bool) -> Self {
        if follows { Self::Profile } else { Self::Pinned }
    }
}
impl From<ModelSelection> for bool {
    fn from(value: ModelSelection) -> Self {
        value == ModelSelection::Profile
    }
}

pub use crate::supervised_work::ExecutionCeiling;
pub mod input_receipts;
use input_receipts::InputReceipts;

/// The counters and settings a session persists.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StoredStats {
    /// This child is never a normal resumable execution. No native permit is serialized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_ceiling: Option<ExecutionCeiling>,
    /// Schema for decoding this snapshot.
    #[serde(default)]
    pub schema_version: StatsVersion,
    /// Messages of this session already reported for usage.
    #[serde(default)]
    pub billed: usize,
    /// Model requests reported for usage.
    #[serde(default)]
    pub requests: u64,
    /// Provider-reported cost, summed.
    #[serde(default)]
    pub cost: f64,
    /// Requests that carried no cost.
    #[serde(default)]
    pub unpriced: u64,
    /// Input tokens, summed over reported requests.
    #[serde(default)]
    pub input_tokens: u64,
    /// Output tokens, summed over reported requests.
    #[serde(default)]
    pub output_tokens: u64,
    /// Prompt tokens the provider served from its cache, summed.
    #[serde(default)]
    pub cache_read_tokens: u64,
    /// Prompt tokens the provider wrote to its cache, summed.
    #[serde(default)]
    pub cache_write_tokens: u64,
    /// The input tokens of the last request: the context the session holds.
    #[serde(default)]
    pub context_used: u64,
    /// Highest RAEP turn id assigned to this logical session.
    #[serde(default)]
    pub last_turn: u64,
    /// Durable turn-to-conversation boundaries, including compacted ancestors.
    #[serde(default)]
    pub turn_boundaries: Vec<TurnBoundary>,
    /// Logical turn admitted but not yet associated with a durable terminal graph head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_terminal_turn: Option<u64>,
    /// The identity reserved with this pending turn and transferred to its boundary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_public_id: Option<PublicTurnId>,
    /// History items retained after their turns leave the active model context.
    #[serde(default)]
    pub rewound_history: Vec<RewoundItem>,
    /// Origin metadata for imported session history.
    #[serde(default)]
    pub imported_from: Option<norte_code_wire::ImportedFrom>,
    /// Imported root session awaits its first controller attachment.
    #[serde(default)]
    pub imported_suspended: bool,
    /// Agent profile selected when this session was created.
    #[serde(default)]
    pub agent_profile: Option<String>,
    /// Optional non-global agent declaration; older sessions only have a registered profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_binding: Option<norte::BlobId>,
    /// The history length written by the last compaction.
    #[serde(default)]
    pub compaction_baseline: usize,
    /// The session-wide reasoning override, when one was set.
    #[serde(default)]
    pub reasoning: Option<Reasoning>,
    /// A reasoning override for the next turn only.
    #[serde(default)]
    pub pending_reasoning: Option<Reasoning>,
    /// Messages queued for the next turn boundary, in arrival order.
    #[serde(default)]
    pub pending_steers: Vec<Steered>,
    /// Private namespaced state; absent on legacy rows and never portable across sessions.
    #[serde(
        default,
        skip_serializing_if = "crate::extension_state::ExtensionState::is_empty"
    )]
    pub extension_state: crate::extension_state::ExtensionState,
    /// Host input receipts survive compaction and rewind but never cross logical sessions.
    #[serde(default, skip_serializing_if = "InputReceipts::is_empty")]
    pub input_receipts: InputReceipts,
    /// Protected, bounded work claims; never the plugin-writable state namespace.
    #[serde(
        default,
        skip_serializing_if = "crate::supervised_work::WorkLedger::is_empty"
    )]
    pub supervised_work: crate::supervised_work::WorkLedger,
    /// Protected child-side receipts, saved atomically with its pending FIFO.
    #[serde(
        default,
        skip_serializing_if = "crate::supervised_work::MessageReceipts::is_empty"
    )]
    pub child_messages: crate::supervised_work::MessageReceipts,
    /// Active request-only checkpoint. Stored ownership is not a runtime grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_projection: Option<crate::context_projection::ActiveProjection>,
    /// Explicit prompt transitions. Never inferred from a config reload.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompt_revisions: Vec<PromptRevision>,
    /// Whether the model tracks this agent's configured default. Legacy records stay pinned.
    #[serde(default, rename = "follows_profile_model")]
    pub model_selection: ModelSelection,
    /// A model switch accepted while the session was busy.
    #[serde(default)]
    pub pending_model: Option<crate::pending_model::PendingModel>,
    /// Persistent session ceiling; the host also checks live tool policy.
    #[serde(flatten)]
    pub tool_selection: ToolSelection,
    /// The parent session this one was spawned from.
    #[serde(default)]
    pub parent_client: Option<SessionKey>,
    /// The tool call that created this child.
    #[serde(default)]
    pub parent_tool_call_id: Option<String>,
    /// Terminal delegation state, if the child has ended.
    #[serde(default)]
    pub child_state: Option<ChildTerminalState>,
    /// The lifetime policy for a delegated session.
    #[serde(default)]
    pub child_lifetime: Option<ChildLifetime>,
    /// The delegation depth: 0 for a session the client made.
    #[serde(default)]
    pub depth: u32,
    /// Whether the delegator is suspended.
    #[serde(default)]
    pub delegator_suspended: bool,
    /// Messages held while the delegator is suspended.
    #[serde(default)]
    pub delegator_queue: Vec<String>,
    /// Messages queued for a child turn after its current run.
    #[serde(default)]
    pub pending_delegator_messages: Vec<crate::supervised_work::QueuedMessage>,
    /// The outstanding delegator question, when one exists.
    #[serde(default)]
    pub pending_delegator_question_id: Option<String>,
    /// Turn ids pinned verbatim through compaction.
    #[serde(default)]
    pub pinned_turn_ids: HashSet<String>,
    /// When the session last finished a turn, in milliseconds since the
    /// epoch. The honest "última interacción" the session list shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity_at_ms: Option<i64>,
    /// When a client last attached or sent work, in epoch milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_interaction_at_ms: Option<i64>,
    /// Whether the session has been archived after its idle lifetime.
    #[serde(default)]
    pub archived: bool,
}

/// The opaque, session-scoped identity used by a client to address a turn.
pub use raep_types::TurnId as PublicTurnId;

/// The immutable conversation head reached when one turn finished.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct TurnBoundary {
    /// The exact identifier exposed to clients. Absent in older stored boundaries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_id: Option<PublicTurnId>,
    /// Local turn number.
    pub turn: u64,
    /// Graph owning the head.
    pub session: norte::SessionId,
    /// Last node in this turn, if present.
    pub head: Option<norte::NodeId>,
}

/// Persisted terminal result of a child delegation.
///
/// The two terminal states of the protocol's `ChildState`, with their wire
/// spelling derived rather than written out in three places: the persistence
/// layer, the loader and the reader all used to spell `"failed"` themselves.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChildTerminalState {
    /// The child ended with an unrecoverable error.
    Failed,
    /// The child was stopped by its parent.
    Stopped,
}

/// One message retained after its turn left the active context.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RewoundItem {
    /// Exact public identity carried by the removed turn's retained boundary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_id: Option<PublicTurnId>,
    /// The turn it belonged to.
    pub turn: u64,
    /// Who spoke.
    pub role: MessageRole,
    /// What kind of content it is.
    pub kind: ReplayedKind,
    /// The text.
    pub text: String,
    /// When it was said, in Unix milliseconds.
    pub timestamp: i64,
    /// The call it belongs to, for a tool call or its result.
    #[serde(default)]
    pub call_id: Option<String>,
}

impl From<(u64, MessageRole, ReplayedKind, String, i64, Option<String>)> for RewoundItem {
    fn from(
        (turn, role, kind, text, timestamp, call_id): (
            u64,
            MessageRole,
            ReplayedKind,
            String,
            i64,
            Option<String>,
        ),
    ) -> Self {
        Self {
            public_id: None,
            turn,
            role,
            kind,
            text,
            timestamp,
            call_id,
        }
    }
}

impl From<RewoundItem> for (u64, MessageRole, ReplayedKind, String, i64, Option<String>) {
    fn from(item: RewoundItem) -> Self {
        (
            item.turn,
            item.role,
            item.kind,
            item.text,
            item.timestamp,
            item.call_id,
        )
    }
}

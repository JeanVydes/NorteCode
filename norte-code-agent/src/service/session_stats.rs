//! What a session keeps in its stored `stats` field.
//!
//! The store treats this as opaque, which is right: it is the service's own
//! bookkeeping, not part of the conversation. It used to be built and read by
//! string key, so a field could be written under one name and read under
//! another, and one was written by nobody at all. It is a struct now, and
//! serializing it is the only way its shape reaches the store.

use std::collections::HashSet;

use norte_code_wire::{MessageRole, Reasoning, ReplayedKind, SessionKey};

use super::session_record::{ChildTerminalState, TurnBoundary};
use super::steering::Steered;
use super::subagents::ChildLifetime;

/// The counters and settings a session persists.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct StoredStats {
    /// Messages of this session already reported for usage.
    #[serde(default)]
    pub(super) billed: usize,
    /// Model requests reported for usage.
    #[serde(default)]
    pub(super) requests: u64,
    /// Provider-reported cost, summed.
    #[serde(default)]
    pub(super) cost: f64,
    /// Requests that carried no cost.
    #[serde(default)]
    pub(super) unpriced: u64,
    /// Input tokens, summed over reported requests.
    #[serde(default)]
    pub(super) input_tokens: u64,
    /// Output tokens, summed over reported requests.
    #[serde(default)]
    pub(super) output_tokens: u64,
    /// Prompt tokens the provider served from its cache, summed.
    #[serde(default)]
    pub(super) cache_read_tokens: u64,
    /// Prompt tokens the provider wrote to its cache, summed.
    #[serde(default)]
    pub(super) cache_write_tokens: u64,
    /// The input tokens of the last request: the context the session holds.
    #[serde(default)]
    pub(super) context_used: u64,
    /// Highest RAEP turn id assigned to this logical session.
    #[serde(default)]
    pub(super) last_turn: u64,
    /// Durable turn-to-conversation boundaries, including compacted ancestors.
    #[serde(default)]
    pub(super) turn_boundaries: Vec<TurnBoundary>,
    /// History items retained after their turns leave the active model context.
    #[serde(default)]
    pub(super) rewound_history: Vec<RewoundItem>,
    /// Origin metadata for imported session history.
    #[serde(default)]
    pub(super) imported_from: Option<norte_code_wire::ImportedFrom>,
    /// Imported root session awaits its first controller attachment.
    #[serde(default)]
    pub(super) imported_suspended: bool,
    /// Agent profile selected when this session was created.
    #[serde(default)]
    pub(super) agent_profile: Option<String>,
    /// The history length written by the last compaction.
    #[serde(default)]
    pub(super) compaction_baseline: usize,
    /// The session-wide reasoning override, when one was set.
    #[serde(default)]
    pub(super) reasoning: Option<Reasoning>,
    /// A reasoning override for the next turn only.
    #[serde(default)]
    pub(super) pending_reasoning: Option<Reasoning>,
    /// Messages queued for the next turn boundary, in arrival order.
    #[serde(default)]
    pub(super) pending_steers: Vec<Steered>,
    /// A model switch accepted while the session was busy.
    #[serde(default)]
    pub(super) pending_model: Option<norte_code_core::pending_model::PendingModel>,
    /// The tool selection frozen when this session was created.
    #[serde(flatten)]
    pub(super) tool_selection: super::ToolSelection,
    /// The parent session this one was spawned from.
    #[serde(default)]
    pub(super) parent_client: Option<SessionKey>,
    /// The tool call that created this child.
    #[serde(default)]
    pub(super) parent_tool_call_id: Option<String>,
    /// Terminal delegation state, if the child has ended.
    #[serde(default)]
    pub(super) child_state: Option<ChildTerminalState>,
    #[serde(default)]
    pub(super) child_lifetime: Option<ChildLifetime>,
    /// The delegation depth: 0 for a session the client made.
    #[serde(default)]
    pub(super) depth: u32,
    /// Whether the delegator is suspended.
    #[serde(default)]
    pub(super) delegator_suspended: bool,
    /// Messages held while the delegator is suspended.
    #[serde(default)]
    pub(super) delegator_queue: Vec<String>,
    /// Messages queued for a child turn after its current run.
    #[serde(default)]
    pub(super) pending_delegator_messages: Vec<String>,
    #[serde(default)]
    pub(super) pending_delegator_question_id: Option<String>,
    /// Turn ids pinned verbatim through compaction.
    #[serde(default)]
    pub(super) pinned_turn_ids: HashSet<String>,
    /// When the session last finished a turn, in milliseconds since the
    /// epoch. The honest "última interacción" the session list shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) activity_at_ms: Option<i64>,
    /// When a client last attached or sent work, in epoch milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) last_interaction_at_ms: Option<i64>,
    /// Whether the session has been archived after its idle lifetime.
    #[serde(default)]
    pub(super) archived: bool,
}

impl StoredStats {
    /// Reads the stats a stored session carries, including the shapes an older
    /// build wrote.
    ///
    /// # Errors
    ///
    /// Returns the deserialization error when the stored value is not an
    /// object this build understands.
    pub(super) fn read(value: &serde_json::Value) -> Result<Self, serde_json::Error> {
        let mut stats: Self = serde_json::from_value(value.clone()).or_else(|error| {
            // A row written before `stats` was typed has the same keys; a
            // value that is missing is what the defaults are for, but a value
            // of the wrong type is a real error and travels.
            if value.is_object() {
                Err(error)
            } else {
                Ok(Self::default())
            }
        })?;
        stats.repair_legacy_steers();
        Ok(stats)
    }

    /// Gives the messages stored before ids existed one apiece.
    fn repair_legacy_steers(&mut self) {
        for steered in &mut self.pending_steers {
            if steered.id.is_empty() {
                steered.id = uuid::Uuid::new_v4().to_string();
            }
        }
    }

    /// The stats of a session record, as the store keeps them.
    pub(super) fn from_record(record: &super::session_record::SessionRecord) -> Self {
        Self {
            billed: record.durable.accounting.billed,
            requests: record.durable.accounting.requests,
            cost: record.durable.accounting.cost,
            unpriced: record.durable.accounting.unpriced,
            input_tokens: record.durable.accounting.input_tokens,
            output_tokens: record.durable.accounting.output_tokens,
            cache_read_tokens: record.durable.accounting.cache_read_tokens,
            cache_write_tokens: record.durable.accounting.cache_write_tokens,
            context_used: record.durable.accounting.context_used,
            last_turn: record.live.last_turn,
            turn_boundaries: record.durable.turn_boundaries.clone(),
            rewound_history: record
                .durable
                .rewound_history
                .iter()
                .cloned()
                .map(Into::into)
                .collect(),
            imported_from: record.durable.imported_from.clone(),
            imported_suspended: record.durable.imported_suspended,
            agent_profile: record.durable.agent_profile.clone(),
            compaction_baseline: record.durable.compaction_baseline,
            reasoning: record.durable.reasoning.clone(),
            pending_reasoning: record.durable.pending_reasoning.clone(),
            pending_steers: record.live.pending_steers.clone(),
            pending_model: record.durable.pending_model.clone(),
            tool_selection: record.durable.tool_selection.clone(),
            parent_client: record.durable.delegation.parent_client.clone(),
            parent_tool_call_id: record.durable.delegation.parent_tool_call_id.clone(),
            child_state: record.durable.delegation.child_terminal,
            child_lifetime: record.durable.delegation.child_lifetime,
            depth: record.durable.delegation.depth,
            delegator_suspended: record.live.delegator_suspended,
            delegator_queue: record.live.delegator_queue.clone(),
            pending_delegator_messages: record.live.pending_delegator_messages.clone(),
            pending_delegator_question_id: record.live.pending_delegator_question_id.clone(),
            pinned_turn_ids: record.durable.pinned_turn_ids.clone(),
            activity_at_ms: record.live.activity_at_ms,
            last_interaction_at_ms: record.live.last_interaction_at_ms,
            archived: record.durable.archived,
        }
    }

    /// Serializes the stats for the store.
    ///
    /// # Errors
    ///
    /// Returns the serialization error, which a closed struct cannot produce.
    pub(super) fn value(&self) -> Result<serde_json::Value, serde_json::Error> {
        serde_json::to_value(self)
    }
}

/// One message retained after its turn left the active context.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct RewoundItem {
    /// The turn it belonged to.
    pub(super) turn: u64,
    /// Who spoke.
    pub(super) role: MessageRole,
    /// What kind of content it is.
    pub(super) kind: ReplayedKind,
    /// The text.
    pub(super) text: String,
    /// When it was said, in Unix milliseconds.
    pub(super) timestamp: i64,
    /// The call it belongs to, for a tool call or its result.
    #[serde(default)]
    pub(super) call_id: Option<String>,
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

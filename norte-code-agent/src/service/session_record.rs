//! What the service remembers about one session.

use std::sync::Arc;

use chrono::DateTime;

use norte_code_wire::{Phase as ProtocolPhase, SessionKey};

use crate::provider::ModelSpec as ProviderModelSpec;

use super::StoredSession;
use super::session_parts::{Accounting, DelegationLinks, DurableSession, EphemeralSession};
use super::session_stats::StoredStats;
use super::subagents::ChildLifetime;

/// The immutable conversation head reached when one turn finished.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub(super) struct TurnBoundary {
    pub(super) turn: u64,
    pub(super) session: norte::SessionId,
    pub(super) head: Option<norte::NodeId>,
}

/// Persisted terminal result of a child delegation.
///
/// The two terminal states of the protocol's `ChildState`, with their wire
/// spelling derived rather than written out in three places: the persistence
/// layer, the loader and the reader all used to spell `"failed"` themselves.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ChildTerminalState {
    /// The child ended with an unrecoverable error.
    Failed,
    /// The child was stopped by its parent.
    Stopped,
}

/// Parent-side metadata recorded when a child session is created.
pub(super) struct ChildSessionMetadata {
    pub(super) parent: SessionKey,
    pub(super) tool_call_id: String,
    pub(super) title: Option<String>,
    pub(super) task_summary: String,
    pub(super) lifetime: ChildLifetime,
    pub(super) agent_profile: String,
    pub(super) system_prompt: String,
    pub(super) cancel: Arc<norte::Cancellation>,
}

/// What the service remembers about a session.
///
/// It is three parts by lifecycle: what a restart restores ([`DurableSession`]),
/// what only a live run has ([`EphemeralSession`]), and the counters both
/// read. The fields are reached through those parts, so it is visible which
/// half a change belongs to.
#[derive(Debug)]
pub(super) struct SessionRecord {
    /// What the session is, kept across a restart.
    pub(super) durable: DurableSession,
    /// What the running process adds to it.
    pub(super) live: EphemeralSession,
}

impl SessionRecord {
    /// The engine session the conversation lives in.
    pub(super) fn id(&self) -> norte::SessionId {
        self.durable.id
    }

    /// The phase a client observes.
    pub(super) fn phase(&self) -> ProtocolPhase {
        self.live.phase
    }
}

/// Where a node came from, recorded beside its message.
///
/// An imported node says so, and keeps the source turn's origin and time: the
/// graph has no other place for them once the messages are chained by hand.
#[derive(serde::Serialize)]
struct NodeProvenance {
    kind: &'static str,
    origin: Option<serde_json::Value>,
    source_timestamp: Option<i64>,
}

/// Builds the record of a stored session.
pub(super) fn record_from(
    entry: StoredSession,
    spec: Option<ProviderModelSpec>,
    phase: ProtocolPhase,
) -> SessionRecord {
    let stats = StoredStats::read(&entry.stats).unwrap_or_else(|error| {
        tracing::warn!(
            session = %entry.key,
            %error,
            "stored session stats are not readable; starting from zero"
        );
        StoredStats::default()
    });
    SessionRecord {
        durable: DurableSession {
            id: entry.norte,
            title: entry.title,
            title_source: entry.title_source,
            spec,
            agent_profile: stats.agent_profile,
            pending_model: stats.pending_model,
            created_at: entry.created_at,
            reasoning: stats.reasoning,
            pending_reasoning: stats.pending_reasoning,
            pinned_turn_ids: stats.pinned_turn_ids,
            tool_selection: stats.tool_selection,
            denied_tools: entry.denied_tools,
            allowed_tools: entry.allowed_tools,
            compacted_from: entry.compacted_from,
            compaction_baseline: stats.compaction_baseline,
            turn_boundaries: stats.turn_boundaries,
            rewound_history: stats.rewound_history.into_iter().map(Into::into).collect(),
            imported_from: stats.imported_from,
            imported_suspended: stats.imported_suspended,
            archived: stats.archived,
            delegation: DelegationLinks {
                parent_client: stats.parent_client,
                parent_tool_call_id: stats.parent_tool_call_id,
                child_lifetime: stats.child_lifetime,
                child_terminal: stats.child_state,
                depth: stats.depth,
            },
            accounting: Accounting {
                billed: stats.billed,
                requests: stats.requests,
                cost: stats.cost,
                unpriced: stats.unpriced,
                input_tokens: stats.input_tokens,
                output_tokens: stats.output_tokens,
                cache_read_tokens: stats.cache_read_tokens,
                cache_write_tokens: stats.cache_write_tokens,
                context_used: stats.context_used,
            },
        },
        live: EphemeralSession {
            phase,
            last_turn: stats.last_turn,
            activity_at_ms: stats.activity_at_ms,
            last_interaction_at_ms: stats
                .last_interaction_at_ms
                .or(stats.activity_at_ms)
                // Older stored children have no explicit interaction timestamp.
                // Their creation time is the only safe lower bound to age them.
                .or_else(|| Some(entry.created_at.timestamp_millis())),
            pending_steers: stats.pending_steers,
            delegator_suspended: stats.delegator_suspended,
            delegator_queue: stats.delegator_queue,
            pending_delegator_messages: stats.pending_delegator_messages,
            pending_delegator_question_id: stats.pending_delegator_question_id,
            ..EphemeralSession::default()
        },
    }
}

pub(super) fn imported_history_nodes(
    session_id: norte::SessionId,
    mut parent: Option<norte::NodeId>,
    items: Vec<super::ImportedHistoryItem>,
) -> (
    Vec<crate::runtime::Node>,
    Option<norte::NodeId>,
    Vec<TurnBoundary>,
    u64,
) {
    let mut nodes = Vec::with_capacity(items.len());
    let mut boundaries = Vec::new();
    let mut current_source_turn: Option<String> = None;
    let mut current_turn = 0_u64;
    let mut current_turn_head = None;
    for (index, item) in items.into_iter().enumerate() {
        let source_turn = item.turn_id.clone().unwrap_or_else(|| {
            if item.role == norte_code_wire::TextRole::User || current_source_turn.is_none() {
                format!("imported-{index}")
            } else {
                current_source_turn.clone().unwrap_or_default()
            }
        });
        if current_source_turn.as_deref() != Some(source_turn.as_str()) {
            if let Some(head) = current_turn_head.take() {
                boundaries.push(TurnBoundary {
                    turn: current_turn,
                    session: session_id,
                    head: Some(head),
                });
            }
            current_turn = current_turn.saturating_add(1);
            current_source_turn = Some(source_turn);
        }
        let message = if item.role == norte_code_wire::TextRole::User {
            norte::Message::user(item.content)
        } else {
            norte::Message::assistant(item.content)
        };
        let mut node = crate::runtime::Node::message(message, parent);
        node.metadata.insert(
            "provenance".to_owned(),
            serde_json::to_value(NodeProvenance {
                kind: "imported",
                origin: item.origin,
                source_timestamp: item.timestamp,
            })
            .unwrap_or_default(),
        );
        if let Some(timestamp) = item.timestamp
            && let Some(created_at) = DateTime::from_timestamp_millis(timestamp)
        {
            node.created_at = created_at;
        }
        parent = Some(node.id);
        current_turn_head = Some(node.id);
        nodes.push(node);
    }
    if let Some(head) = current_turn_head {
        boundaries.push(TurnBoundary {
            turn: current_turn,
            session: session_id,
            head: Some(head),
        });
    }
    (nodes, parent, boundaries, current_turn)
}

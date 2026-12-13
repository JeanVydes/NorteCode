//! What the service remembers about one session.

use std::sync::Arc;

use chrono::DateTime;

use norte_code_wire::{Phase as ProtocolPhase, SessionKey};

use crate::provider::ModelSpec as ProviderModelSpec;

use super::session_parts::{Accounting, DelegationLinks, DurableSession, EphemeralSession};
use super::subagents::ChildLifetime;
use super::{SessionRecord, StoredSession};

pub(super) use norte_code_core::session_stats::{ChildTerminalState, TurnBoundary};

/// Parent-side metadata recorded when a child session is created.
pub(super) struct ChildSessionMetadata {
    pub(super) fixed: Option<crate::provider::NativeGrant>,
    pub(super) parent: SessionKey,
    pub(super) tool_call_id: String,
    pub(super) title: Option<String>,
    pub(super) task_summary: String,
    pub(super) lifetime: ChildLifetime,
    pub(super) agent_profile: String,
    pub(super) system_prompt: String,
    pub(super) cancel: Arc<norte::Cancellation>,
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
    agent_binding: Option<norte_code_config::SessionAgentBinding>,
) -> SessionRecord {
    let mut stats = entry.stats.unwrap_or_default();
    stats
        .child_messages
        .recover(&mut stats.pending_delegator_messages);
    let ambiguous = stats
        .pending_delegator_messages
        .iter()
        .filter(|m| m.is_quarantined())
        .count();
    if ambiguous != 0 {
        tracing::warn!(session=%entry.key, ambiguous, "legacy child input retained in FIFO for manual reconciliation; automatic dispatch blocked");
    }
    for (position, steer) in stats.pending_steers.iter_mut().enumerate() {
        if steer.id.is_empty() {
            steer.id = format!("legacy:{}:{position}", entry.norte);
        }
    }
    SessionRecord::new(
        entry.norte,
        DurableSession {
            title: entry.title,
            title_source: entry.title_source,
            spec,
            agent_profile: stats.agent_profile,
            binding_content: stats.agent_binding,
            agent_binding,
            extension_state: stats.extension_state,
            input_receipts: stats.input_receipts,
            supervised_work: stats.supervised_work,
            child_messages: stats.child_messages,
            active_projection: stats.active_projection,
            prompt_revisions: stats.prompt_revisions,
            model_selection: stats.model_selection,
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
            pending_terminal_turn: stats.pending_terminal_turn,
            pending_public_id: stats.pending_public_id,
            rewound_history: stats.rewound_history,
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
        EphemeralSession {
            fixed_text: stats.execution_ceiling.is_some(),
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
    )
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
                    public_id: None,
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
            public_id: None,
            turn: current_turn,
            session: session_id,
            head: Some(head),
        });
    }
    (nodes, parent, boundaries, current_turn)
}

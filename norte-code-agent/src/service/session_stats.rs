//! Snapshots of durable session bookkeeping.
pub(super) use norte_code_core::session_stats::StoredStats;

impl From<&super::session_index::SessionRecord> for StoredStats {
    /// The stats of a session record, as the store keeps them.
    fn from(record: &super::session_index::SessionRecord) -> Self {
        Self {
            schema_version: norte_code_core::session_stats::StatsVersion::V1,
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
            pending_terminal_turn: record.durable.pending_terminal_turn,
            pending_public_id: record.durable.pending_public_id.clone(),
            rewound_history: record.durable.rewound_history.clone(),
            imported_from: record.durable.imported_from.clone(),
            imported_suspended: record.durable.imported_suspended,
            agent_profile: record.durable.agent_profile.clone(),
            agent_binding: record.durable.binding_content,
            compaction_baseline: record.durable.compaction_baseline,
            reasoning: record.durable.reasoning.clone(),
            pending_reasoning: record.durable.pending_reasoning.clone(),
            pending_steers: record.live.pending_steers.clone(),
            extension_state: record.durable.extension_state.clone(),
            execution_ceiling: record
                .live
                .fixed_text
                .then_some(norte_code_core::session_stats::ExecutionCeiling::FixedText),
            input_receipts: record.durable.input_receipts.clone(),
            supervised_work: record.durable.supervised_work.clone(),
            child_messages: record.durable.child_messages.clone(),
            active_projection: record.durable.active_projection.clone(),
            prompt_revisions: record.durable.prompt_revisions.clone(),
            model_selection: record.durable.model_selection,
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
}

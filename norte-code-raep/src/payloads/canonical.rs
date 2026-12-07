use norte_code_wire::ServerEventKind;
use serde_json::Value;

#[allow(clippy::wildcard_imports)]
use super::*;

#[allow(clippy::too_many_lines)]
pub(crate) fn canonical_event_payload(kind: &ServerEventKind) -> Value {
    let payload = match kind {
        ServerEventKind::SessionCreated(created) => CanonicalEvent::SessionCreated {
            title: &created.title,
        },
        ServerEventKind::SessionList(listed) => CanonicalEvent::SessionList {
            sessions: serialized(&listed.sessions),
        },
        ServerEventKind::SessionDeleted => CanonicalEvent::SessionDeleted,
        ServerEventKind::SessionRenamed(renamed) => CanonicalEvent::SessionRenamed {
            title: &renamed.title,
        },
        ServerEventKind::SessionForked(forked) => CanonicalEvent::SessionForked {
            from_session_id: forked.from.as_str(),
            from_turn_id: forked.from_turn_id.as_deref(),
            title: forked.title.as_deref(),
        },
        ServerEventKind::TurnStarted(started) => CanonicalEvent::TurnStarted { turn: started.turn },
        ServerEventKind::Delta(delta) => CanonicalEvent::TokenDelta {
            turn: delta.turn,
            delta: serialized(&delta.delta),
        },
        ServerEventKind::ToolStarted(started) => CanonicalEvent::ToolCallStarted {
            turn: started.turn,
            call_id: &started.call_id,
            tool: &started.tool,
            arguments: &started.arguments,
            source: &started.source,
            origin: &started.origin,
        },
        ServerEventKind::ToolOutput(output) => CanonicalEvent::JobProgressDelta {
            turn: output.turn,
            call_id: &output.call_id,
            tool: &output.tool,
            stream: serialized(output.stream),
            text: &output.text,
            last: output.last,
        },
        ServerEventKind::ToolFinished(finished) => CanonicalEvent::ToolCallFinished {
            turn: finished.turn,
            call_id: &finished.call_id,
            tool: &finished.tool,
            is_error: finished.is_error,
            error: &finished.error,
            output: &finished.output,
            truncated: finished.truncated,
            detached: finished.detached,
            duration_ms: finished.duration_ms,
        },
        ServerEventKind::PluginMessageInjected(injected) => CanonicalEvent::PluginMessageInjected {
            plugin_id: injected.plugin_id.as_str(),
            call_id: &injected.call_id,
            parts: injected.parts,
        },
        ServerEventKind::PluginMessageRejected(rejected) => CanonicalEvent::PluginMessageRejected {
            plugin_id: rejected.plugin_id.as_str(),
            call_id: &rejected.call_id,
            reason: rejected.reason.as_str(),
        },
        ServerEventKind::JobList(listed) => CanonicalEvent::JobList {
            jobs: serialized(&listed.jobs),
        },
        ServerEventKind::JobsStopped(stopped) => CanonicalEvent::JobsStopped {
            stopped: stopped.stopped,
        },
        ServerEventKind::JobStarted(started) => CanonicalEvent::JobStarted {
            job_id: &started.id,
            tool_call_id: &started.tool_call_id,
            command: &started.label,
            started_at: started.started_at,
            limits: started.limits.as_ref(),
        },
        ServerEventKind::JobProgressDelta(progress) => CanonicalEvent::DetachedJobProgress {
            job_id: &progress.job_id,
            stream: serialized(progress.stream),
            delta: &progress.delta,
            index: progress.index,
        },
        ServerEventKind::JobFinished(finished) => {
            let new_turn_id = finished.new_turn_id.map(|turn| turn.to_string());
            let injected_into_turn_id = finished.injected_into_turn_id.map(|turn| turn.to_string());
            CanonicalEvent::JobFinished {
                job_id: &finished.job.id,
                job: &finished.job,
                triggered_new_turn: finished.triggered_new_turn,
                new_turn_id,
                injected_into_turn_id,
            }
        }
        ServerEventKind::TurnActive(active) => CanonicalEvent::TurnStateChanged {
            turn: active.turn.turn_id.parse().ok(),
            state: TurnStateChangedPayload {
                state: active_turn_state(active.turn.phase),
                phase: None,
                committed: None,
                reason: None,
            },
        },
        ServerEventKind::AttachmentState(snapshot) => CanonicalEvent::AttachmentState {
            client_id: &snapshot.client_id,
            revoked: snapshot.revoked,
            mode: &snapshot.mode,
            active_turn: &snapshot.active_turn,
        },
        ServerEventKind::SessionPhaseChanged(changed) => CanonicalEvent::SessionPhaseChanged {
            turn: changed.turn,
            phase: changed.phase,
        },
        ServerEventKind::TurnPhase(phase_event) => CanonicalEvent::TurnStateChanged {
            turn: Some(phase_event.turn),
            state: TurnStateChangedPayload {
                state: match phase_event.phase {
                    norte_code_wire::TurnPhaseName::Queued => CanonicalTurnState::Queued,
                    norte_code_wire::TurnPhaseName::Started => CanonicalTurnState::Started,
                    norte_code_wire::TurnPhaseName::Reasoning => CanonicalTurnState::Reasoning,
                    norte_code_wire::TurnPhaseName::Responding => CanonicalTurnState::Responding,
                    norte_code_wire::TurnPhaseName::PreparingTool => {
                        CanonicalTurnState::PreparingTool
                    }
                    norte_code_wire::TurnPhaseName::Compacting => CanonicalTurnState::Compacting,
                    norte_code_wire::TurnPhaseName::Retrying => CanonicalTurnState::Retrying,
                    norte_code_wire::TurnPhaseName::CallingProvider => {
                        CanonicalTurnState::CallingProvider
                    }
                    norte_code_wire::TurnPhaseName::ExecutingTool => {
                        CanonicalTurnState::ExecutingTool
                    }
                    norte_code_wire::TurnPhaseName::AwaitingApproval => {
                        CanonicalTurnState::AwaitingApproval
                    }
                },
                phase: None,
                committed: None,
                reason: None,
            },
        },
        ServerEventKind::InputAccepted(accepted) => CanonicalEvent::UserInputAccepted {
            ids: vec![accepted.turn_id.clone()],
            messages: Vec::new(),
        },
        ServerEventKind::TurnFinished(finished) => CanonicalEvent::TurnStateChanged {
            turn: Some(finished.turn),
            state: TurnStateChangedPayload {
                state: CanonicalTurnState::Finished,
                phase: Some(finished.phase),
                committed: Some(finished.committed),
                reason: None,
            },
        },
        ServerEventKind::TurnStopped(stopped) => CanonicalEvent::TurnStateChanged {
            turn: None,
            state: TurnStateChangedPayload {
                state: CanonicalTurnState::Stopped,
                phase: None,
                committed: None,
                reason: Some(stopped.reason.clone()),
            },
        },
        ServerEventKind::RequestReconstructed(request) => CanonicalEvent::RequestCompleted {
            turn: request.turn,
            index: request.index,
            usage: serialized(&request.usage),
            cost_usd: request.cost_usd,
            truncated: request.truncated,
            duration_ms: request.duration_ms,
            first_token_ms: request.first_token_ms,
            tokens_per_second: request.tokens_per_second,
            cache_hit: request.cache_hit,
            tools: &request.tools,
            provider: request.provider.clone(),
            model: request.model.clone(),
        },
        ServerEventKind::Committed(committed) => CanonicalEvent::Committed {
            turn: committed.turn,
            version: committed.version,
        },
        ServerEventKind::MessageReplayed(replayed) => CanonicalEvent::HistoryMessage {
            index: replayed.index,
            role: replayed.role,
            kind: replayed.kind,
            text: &replayed.text,
            call_id: replayed.call_id.as_deref(),
        },
        ServerEventKind::SessionTodos(todos) => CanonicalEvent::SessionTodos {
            todos: &todos.todos,
        },
        ServerEventKind::CompactionStarted(started) => CanonicalEvent::ContextUpdate {
            state: CompactionState::Started,
            reason: Some(serialized(started.reason)),
            compacted: None,
            summary: None,
            error: None,
            norte_session: None,
        },
        ServerEventKind::CompactionFinished(finished) => CanonicalEvent::ContextUpdate {
            state: CompactionState::Finished,
            reason: None,
            compacted: Some(finished.compacted),
            summary: finished.summary.as_deref(),
            error: finished.error.as_deref(),
            norte_session: finished.norte_session.as_deref(),
        },
        ServerEventKind::SessionStats(stats) => CanonicalEvent::SessionStats {
            input_tokens: stats.input_tokens,
            output_tokens: stats.output_tokens,
            cache_read_tokens: stats.cache_read_tokens,
            cache_write_tokens: stats.cache_write_tokens,
            cost_usd: stats.cost_usd,
            requests: stats.requests,
            context_used: stats.context_used,
            context_window: stats.context_window,
        },
        ServerEventKind::CostUpdated(updated) => CanonicalEvent::CostUpdated {
            total_usd: updated.total_usd,
            requests: updated.requests,
        },
        ServerEventKind::CostNotReported(not_reported) => CanonicalEvent::CostNotReported {
            requests: not_reported.requests,
        },
        ServerEventKind::PluginList(listed) => CanonicalEvent::PluginList {
            plugins: serialized(&listed.plugins),
        },
        ServerEventKind::PluginCommandCompleted(completed) => {
            CanonicalEvent::PluginCommandCompleted {
                command: &completed.command,
                message: &completed.message,
            }
        }
        ServerEventKind::PluginChanged(changed) => CanonicalEvent::PluginChanged {
            operation: &changed.operation,
            name: &changed.name,
        },
        ServerEventKind::PluginProgress(progress) => CanonicalEvent::PluginProgress {
            operation: &progress.operation,
            step: progress.step,
            total: progress.total,
            stage: &progress.stage,
        },
        ServerEventKind::SteerApplied(applied) => CanonicalEvent::UserInputAccepted {
            ids: applied.ids.clone(),
            messages: applied.messages.clone(),
        },
        ServerEventKind::ModelChanged(changed) => CanonicalEvent::AgentChanged {
            change: AgentChange::ModelChanged,
            provider: Some(&changed.provider),
            model: Some(&changed.model),
            details: None,
        },
        ServerEventKind::ModelQueued(changed) => CanonicalEvent::AgentChanged {
            change: AgentChange::ModelQueued,
            provider: Some(&changed.provider),
            model: Some(&changed.model),
            details: None,
        },
        ServerEventKind::ReasoningDowngraded(downgraded) => CanonicalEvent::AgentChanged {
            change: AgentChange::ReasoningDowngraded,
            provider: None,
            model: None,
            details: Some(payload(norte_code_wire::ReasoningDowngradedEvent {
                from: downgraded.from.clone(),
                to: downgraded.to.clone(),
                reason: downgraded.reason.clone(),
            })),
        },
        ServerEventKind::CatalogUpdated(updated) => CanonicalEvent::AgentChanged {
            change: AgentChange::CatalogUpdated,
            provider: None,
            model: None,
            details: Some(payload(CatalogUpdatedDetails {
                models: updated.models,
            })),
        },
        ServerEventKind::SecretSaved(saved) => CanonicalEvent::AgentChanged {
            change: AgentChange::SecretSaved,
            provider: Some(saved.provider.as_str()),
            model: None,
            details: None,
        },
        ServerEventKind::SecretDeleted(deleted) => CanonicalEvent::AgentChanged {
            change: AgentChange::SecretDeleted,
            provider: Some(deleted.provider.as_str()),
            model: None,
            details: None,
        },
        ServerEventKind::CatalogDetail(detail) => CanonicalEvent::AgentCatalog {
            kind: CatalogKind::Providers,
            entries: payload(CatalogDetailPayload {
                providers: detail.providers.clone(),
                models: detail.models.clone(),
            }),
        },
        ServerEventKind::PlanList(listed) => CanonicalEvent::AgentCatalog {
            kind: CatalogKind::Plans,
            entries: serialized(&listed.plans),
        },
        ServerEventKind::ModelList(listed) => CanonicalEvent::AgentCatalog {
            kind: CatalogKind::Models,
            entries: serialized(&listed.models),
        },
        ServerEventKind::SkillList(listed) => CanonicalEvent::AgentCatalog {
            kind: CatalogKind::Skills,
            entries: payload(SkillCatalogEntries {
                skills: listed.skills.clone(),
                warnings: listed.warnings.clone(),
            }),
        },
        ServerEventKind::SkillsUpdated(updated) => CanonicalEvent::AgentChanged {
            change: AgentChange::SkillsUpdated,
            provider: None,
            model: None,
            details: Some(payload(SkillsUpdatedDetails {
                skills: updated.skills,
            })),
        },
        ServerEventKind::RetryScheduled(scheduled) => CanonicalEvent::ProviderRetry {
            turn: scheduled.turn,
            state: ProviderRetryState::Scheduled,
            attempt: scheduled.attempt,
            delay_ms: Some(scheduled.delay_ms),
            reason: Some(&scheduled.reason),
        },
        ServerEventKind::RetryStarted(started) => CanonicalEvent::ProviderRetry {
            turn: started.turn,
            state: ProviderRetryState::Started,
            attempt: started.attempt,
            delay_ms: None,
            reason: None,
        },
        ServerEventKind::Error(error) => CanonicalEvent::Error {
            code: &error.code,
            message: &error.message,
        },
        ServerEventKind::Telemetry(telemetry) => CanonicalEvent::ServiceData {
            kind: ServiceDataKind::Telemetry,
            data: serialized(&telemetry.records),
        },
        ServerEventKind::TelemetryOverview(overview) => CanonicalEvent::ServiceData {
            kind: ServiceDataKind::TelemetryOverview,
            data: serialized(&overview.overview),
        },
        ServerEventKind::ToolList(listed) => CanonicalEvent::ServiceData {
            kind: ServiceDataKind::ToolList,
            data: serialized(&listed.tools),
        },
        ServerEventKind::McpList(listed) => CanonicalEvent::ServiceData {
            kind: ServiceDataKind::McpList,
            data: payload(norte_code_wire::McpListData {
                servers: listed.servers.clone(),
                failures: listed.failures.clone(),
            }),
        },
        ServerEventKind::SessionExportReady(ready) => CanonicalEvent::SessionExportReady {
            export_id: &ready.export_id,
            bundle: serialized(&ready.bundle),
        },
        ServerEventKind::ImportResult(imported) => CanonicalEvent::ImportResult {
            session_id: &imported.session_id,
            id_map: serialized(&imported.id_map),
        },
        ServerEventKind::ChildSessionStarted(started) => CanonicalEvent::ChildSessionStarted {
            child_session_id: &started.child_session_id,
            agent_id: &started.agent_id,
            tool_call_id: &started.tool_call_id,
            lifetime: &started.lifetime,
            task_summary: &started.task_summary,
        },
        ServerEventKind::ChildSessionUpdated(updated) => CanonicalEvent::ChildSessionUpdated {
            child_session_id: &updated.child_session_id,
            state: &updated.state,
            phase: updated.phase,
            reason: &updated.reason,
            result: updated.result.as_ref(),
            output_schema_valid: updated.output_schema_valid.unwrap_or(false),
        },
        ServerEventKind::DelegatorStateChanged(changed) => CanonicalEvent::DelegatorStateChanged {
            child_session_id: &changed.child_session_id,
            delegator_suspended: changed.delegator_suspended,
            by: changed.by.as_deref().unwrap_or(""),
            queued_messages: changed.queued_messages.unwrap_or(0),
        },
        ServerEventKind::MediaPartCompleted(completed) => CanonicalEvent::MediaPartCompleted {
            turn: completed.turn,
            index: completed.index,
            media: &completed.media,
        },
        ServerEventKind::HistoryPage(page) => CanonicalEvent::HistoryPage {
            items: serialized(&page.items),
            has_more: page.has_more,
        },
        ServerEventKind::HistoryRewound(rewound) => CanonicalEvent::HistoryRewound {
            to_turn_id: &rewound.to_turn_id,
            inclusive: rewound.inclusive,
            rewound_turn_ids: serialized(&rewound.rewound_turn_ids),
            side_effects: serialized(&rewound.side_effects),
            workspace_restored: rewound.workspace_restored,
        },
        ServerEventKind::OutputPartStarted(started) => CanonicalEvent::OutputPartStarted {
            turn: started.turn,
            part_id: &started.part_id,
            index: started.index,
            modality: started.modality,
            mime_type: started.mime_type.clone(),
            streamed: started.streamed,
            bytes_expected: started.bytes_expected,
        },
        ServerEventKind::OutputPartFinished(finished) => CanonicalEvent::OutputPartFinished {
            turn: finished.turn,
            part_id: &finished.part_id,
            index: finished.index,
            modality: finished.modality,
            bytes: finished.bytes,
            sha256: &finished.sha256,
            blob: finished.blob.clone(),
            error: finished.error.clone(),
        },
    };
    serialized(payload)
}

/// The wire turn state a client attached mid-turn is told about.
fn active_turn_state(phase: norte_code_wire::ActiveTurnPhase) -> CanonicalTurnState {
    use norte_code_wire::ActiveTurnPhase;
    match phase {
        ActiveTurnPhase::Accepted => CanonicalTurnState::Queued,
        ActiveTurnPhase::CallingProvider => CanonicalTurnState::CallingProvider,
        ActiveTurnPhase::Reasoning => CanonicalTurnState::Reasoning,
        ActiveTurnPhase::Responding => CanonicalTurnState::Responding,
        ActiveTurnPhase::PreparingTool => CanonicalTurnState::PreparingTool,
        ActiveTurnPhase::ExecutingTool => CanonicalTurnState::ExecutingTool,
        ActiveTurnPhase::Compacting => CanonicalTurnState::Compacting,
        ActiveTurnPhase::Retrying => CanonicalTurnState::Retrying,
    }
}

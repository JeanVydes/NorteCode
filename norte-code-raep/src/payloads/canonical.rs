use norte_code_wire::{CanonicalEvent, ServerEventKind};
use serde::Serialize;
use serde_json::Value;

#[allow(clippy::wildcard_imports)]
use super::*;

fn event_payload<T: Serialize>(event: CanonicalEvent, payload: T) -> Value {
    serialized(norte_code_wire::CanonicalEventPayload { event, payload })
}

#[allow(clippy::too_many_lines)]
pub(crate) fn canonical_event_payload(kind: &ServerEventKind) -> Value {
    match kind {
        ServerEventKind::SessionCreated(created) => event_payload(
            CanonicalEvent::SessionCreated,
            norte_code_wire::CanonicalSessionCreated {
                title: created.title.clone(),
            },
        ),
        ServerEventKind::SessionList(listed) => event_payload(
            CanonicalEvent::SessionList,
            norte_code_wire::CanonicalSessionList {
                sessions: listed.sessions.clone(),
            },
        ),
        ServerEventKind::SessionDeleted => serialized(CanonicalEvent::SessionDeleted),
        ServerEventKind::SessionRenamed(renamed) => event_payload(
            CanonicalEvent::SessionRenamed,
            norte_code_wire::CanonicalSessionRenamed {
                title: renamed.title.clone(),
            },
        ),
        ServerEventKind::SessionForked(forked) => event_payload(
            CanonicalEvent::SessionForked,
            norte_code_wire::CanonicalSessionForked {
                from: forked.from.to_string(),
                from_turn_id: forked.from_turn_id.clone(),
                title: forked.title.clone(),
            },
        ),
        ServerEventKind::TurnStarted(started) => event_payload(
            CanonicalEvent::TurnStarted,
            norte_code_wire::CanonicalTurnStarted { turn: started.turn },
        ),
        ServerEventKind::Delta(delta) => event_payload(
            CanonicalEvent::TokenDelta,
            norte_code_wire::CanonicalTokenDelta {
                turn: delta.turn,
                delta: delta.delta.clone(),
            },
        ),
        ServerEventKind::ToolStarted(started) => event_payload(
            CanonicalEvent::ToolCallStarted,
            norte_code_wire::CanonicalToolCallStarted {
                turn: started.turn,
                call_id: started.call_id.clone(),
                tool: started.tool.clone(),
                arguments: started.arguments.clone(),
                source: started.source.clone(),
                origin: started.origin.clone(),
            },
        ),
        ServerEventKind::ToolOutput(output) => event_payload(
            CanonicalEvent::JobProgressDelta,
            norte_code_wire::CanonicalJobProgressDelta {
                turn: output.turn,
                call_id: output.call_id.clone(),
                tool: output.tool.clone(),
                stream: output.stream,
                text: output.text.clone(),
                last: output.last,
            },
        ),
        ServerEventKind::ToolFinished(finished) => event_payload(
            CanonicalEvent::ToolCallFinished,
            norte_code_wire::CanonicalToolCallFinished {
                turn: finished.turn,
                call_id: finished.call_id.clone(),
                tool: finished.tool.clone(),
                is_error: finished.is_error,
                error: finished.error.clone(),
                output: finished.output.clone(),
                truncated: finished.truncated,
                detached: finished.detached,
                duration_ms: finished.duration_ms,
            },
        ),
        ServerEventKind::PluginMessageInjected(injected) => event_payload(
            CanonicalEvent::PluginMessageInjected,
            norte_code_wire::CanonicalPluginMessageInjected {
                plugin_id: injected.plugin_id.to_string(),
                call_id: injected.call_id.clone(),
                parts: injected.parts,
            },
        ),
        ServerEventKind::PluginMessageRejected(rejected) => event_payload(
            CanonicalEvent::PluginMessageRejected,
            norte_code_wire::CanonicalPluginMessageRejected {
                plugin_id: rejected.plugin_id.to_string(),
                call_id: rejected.call_id.clone(),
                reason: rejected.reason.as_str().to_owned(),
            },
        ),
        ServerEventKind::JobList(listed) => event_payload(
            CanonicalEvent::JobList,
            norte_code_wire::CanonicalJobList {
                jobs: listed.jobs.clone(),
            },
        ),
        ServerEventKind::JobsStopped(stopped) => event_payload(
            CanonicalEvent::JobsStopped,
            norte_code_wire::JobsStoppedEvent {
                stopped: stopped.stopped,
            },
        ),
        ServerEventKind::JobStarted(started) => event_payload(
            CanonicalEvent::JobStarted,
            norte_code_wire::CanonicalJobStarted {
                job_id: started.id.clone(),
                tool_call_id: started.tool_call_id.clone(),
                command: started.label.clone(),
                started_at: started.started_at,
                limits: started.limits.clone(),
            },
        ),
        ServerEventKind::JobProgressDelta(progress) => event_payload(
            CanonicalEvent::DetachedJobProgress,
            norte_code_wire::JobProgressDelta {
                job_id: progress.job_id.clone(),
                stream: progress.stream,
                delta: progress.delta.clone(),
                index: progress.index,
            },
        ),
        ServerEventKind::JobFinished(finished) => {
            let new_turn_id = finished.new_turn_id.map(|turn| turn.to_string());
            let injected_into_turn_id = finished.injected_into_turn_id.map(|turn| turn.to_string());
            event_payload(
                CanonicalEvent::JobFinished,
                norte_code_wire::CanonicalJobFinished {
                    job_id: finished.job.id.clone(),
                    job: finished.job.clone(),
                    triggered_new_turn: finished.triggered_new_turn,
                    new_turn_id,
                    injected_into_turn_id,
                },
            )
        }
        ServerEventKind::TurnActive(active) => event_payload(
            CanonicalEvent::TurnStateChanged,
            norte_code_wire::CanonicalTurnStateChanged {
                turn: active.turn.turn_id.parse().ok(),
                state: norte_code_wire::CanonicalTurnStateDetail {
                    state: active_turn_state(active.turn.phase),
                    phase: None,
                    committed: None,
                    reason: None,
                },
            },
        ),
        ServerEventKind::AttachmentState(snapshot) => event_payload(
            CanonicalEvent::AttachmentState,
            norte_code_wire::CanonicalAttachmentState {
                client_id: snapshot.client_id.clone(),
                revoked: snapshot.revoked,
                mode: snapshot.mode.clone(),
                active_turn: snapshot.active_turn.clone(),
            },
        ),
        ServerEventKind::SessionPhaseChanged(changed) => event_payload(
            CanonicalEvent::SessionPhaseChanged,
            norte_code_wire::CanonicalSessionPhaseChanged {
                turn: changed.turn,
                phase: changed.phase,
            },
        ),
        ServerEventKind::TurnPhase(phase_event) => event_payload(
            CanonicalEvent::TurnStateChanged,
            norte_code_wire::CanonicalTurnStateChanged {
                turn: Some(phase_event.turn),
                state: norte_code_wire::CanonicalTurnStateDetail {
                    state: match phase_event.phase {
                        norte_code_wire::TurnPhaseName::Queued => {
                            norte_code_wire::CanonicalTurnState::Queued
                        }
                        norte_code_wire::TurnPhaseName::Started => {
                            norte_code_wire::CanonicalTurnState::Started
                        }
                        norte_code_wire::TurnPhaseName::Reasoning => {
                            norte_code_wire::CanonicalTurnState::Reasoning
                        }
                        norte_code_wire::TurnPhaseName::Responding => {
                            norte_code_wire::CanonicalTurnState::Responding
                        }
                        norte_code_wire::TurnPhaseName::PreparingTool => {
                            norte_code_wire::CanonicalTurnState::PreparingTool
                        }
                        norte_code_wire::TurnPhaseName::Compacting => {
                            norte_code_wire::CanonicalTurnState::Compacting
                        }
                        norte_code_wire::TurnPhaseName::Retrying => {
                            norte_code_wire::CanonicalTurnState::Retrying
                        }
                        norte_code_wire::TurnPhaseName::CallingProvider => {
                            norte_code_wire::CanonicalTurnState::CallingProvider
                        }
                        norte_code_wire::TurnPhaseName::ExecutingTool => {
                            norte_code_wire::CanonicalTurnState::ExecutingTool
                        }
                        norte_code_wire::TurnPhaseName::AwaitingApproval => {
                            norte_code_wire::CanonicalTurnState::AwaitingApproval
                        }
                    },
                    phase: None,
                    committed: None,
                    reason: None,
                },
            },
        ),
        ServerEventKind::InputAccepted(accepted) => event_payload(
            CanonicalEvent::UserInputAccepted,
            norte_code_wire::CanonicalUserInputAccepted {
                ids: vec![accepted.turn_id.clone()],
                messages: Vec::new(),
            },
        ),
        ServerEventKind::TurnFinished(finished) => event_payload(
            CanonicalEvent::TurnStateChanged,
            norte_code_wire::CanonicalTurnStateChanged {
                turn: Some(finished.turn),
                state: norte_code_wire::CanonicalTurnStateDetail {
                    state: if finished.cancelled {
                        norte_code_wire::CanonicalTurnState::Stopped
                    } else {
                        norte_code_wire::CanonicalTurnState::Finished
                    },
                    phase: Some(finished.phase),
                    committed: Some(finished.committed),
                    reason: finished
                        .cancelled
                        .then(|| norte_code_wire::TURN_CANCELLED_REASON.to_owned()),
                },
            },
        ),
        ServerEventKind::TurnStopped(stopped) => event_payload(
            CanonicalEvent::TurnStateChanged,
            norte_code_wire::CanonicalTurnStateChanged {
                turn: stopped.turn,
                state: norte_code_wire::CanonicalTurnStateDetail {
                    state: norte_code_wire::CanonicalTurnState::Stopped,
                    phase: None,
                    committed: None,
                    reason: Some(stopped.reason.clone()),
                },
            },
        ),
        ServerEventKind::RequestReconstructed(request) => event_payload(
            CanonicalEvent::RequestCompleted,
            norte_code_wire::CanonicalRequestCompleted {
                turn: request.turn,
                index: request.index,
                usage: request.usage.clone(),
                cost_usd: request.cost_usd,
                truncated: request.truncated,
                duration_ms: request.duration_ms,
                first_token_ms: request.first_token_ms,
                tokens_per_second: request.tokens_per_second,
                cache_hit: request.cache_hit,
                tools: request.tools.clone(),
                provider: request.provider.clone(),
                model: request.model.clone(),
            },
        ),
        ServerEventKind::Committed(committed) => event_payload(
            CanonicalEvent::Committed,
            norte_code_wire::CanonicalCommitted {
                turn: committed.turn,
                version: committed.version,
            },
        ),
        ServerEventKind::MessageReplayed(replayed) => event_payload(
            CanonicalEvent::HistoryMessage,
            norte_code_wire::CanonicalHistoryMessage {
                index: replayed.index,
                role: replayed.role,
                kind: replayed.kind,
                text: replayed.text.clone(),
                call_id: replayed.call_id.clone(),
            },
        ),
        ServerEventKind::SessionTodos(todos) => event_payload(
            CanonicalEvent::SessionTodos,
            norte_code_wire::CanonicalSessionTodos {
                todos: todos.todos.clone(),
            },
        ),
        ServerEventKind::CompactionStarted(started) => event_payload(
            CanonicalEvent::ContextUpdate,
            norte_code_wire::CanonicalContextUpdate {
                state: norte_code_wire::CanonicalContextState::Started,
                reason: Some(started.reason),
                compacted: None,
                norte_session: None,
                summary: None,
                error: None,
            },
        ),
        ServerEventKind::CompactionFinished(finished) => event_payload(
            CanonicalEvent::ContextUpdate,
            norte_code_wire::CanonicalContextUpdate {
                state: norte_code_wire::CanonicalContextState::Finished,
                reason: None,
                compacted: Some(finished.compacted),
                norte_session: finished.norte_session.clone(),
                summary: finished.summary.clone(),
                error: finished.error.clone(),
            },
        ),
        ServerEventKind::SessionStats(stats) => event_payload(
            CanonicalEvent::SessionStats,
            norte_code_wire::CanonicalSessionStats {
                input_tokens: stats.input_tokens,
                output_tokens: stats.output_tokens,
                cache_read_tokens: stats.cache_read_tokens,
                cache_write_tokens: stats.cache_write_tokens,
                cost_usd: stats.cost_usd,
                requests: stats.requests,
                context_used: stats.context_used,
                context_window: stats.context_window,
            },
        ),
        ServerEventKind::CostUpdated(updated) => event_payload(
            CanonicalEvent::CostUpdated,
            norte_code_wire::CanonicalCostUpdated {
                total_usd: updated.total_usd,
                requests: updated.requests,
            },
        ),
        ServerEventKind::CostNotReported(not_reported) => event_payload(
            CanonicalEvent::CostNotReported,
            norte_code_wire::CanonicalCostNotReported {
                requests: not_reported.requests,
            },
        ),
        ServerEventKind::PluginList(listed) => event_payload(
            CanonicalEvent::PluginList,
            norte_code_wire::CanonicalPluginList {
                plugins: listed.plugins.clone(),
            },
        ),
        ServerEventKind::PluginCommandCompleted(completed) => event_payload(
            CanonicalEvent::PluginCommandCompleted,
            norte_code_wire::CanonicalPluginCommandCompleted {
                command: completed.command.clone(),
                message: completed.message.clone(),
            },
        ),
        ServerEventKind::PluginChanged(changed) => event_payload(
            CanonicalEvent::PluginChanged,
            norte_code_wire::CanonicalPluginChanged {
                operation: changed.operation,
                name: changed.name.clone(),
            },
        ),
        ServerEventKind::PluginProgress(progress) => event_payload(
            CanonicalEvent::PluginProgress,
            norte_code_wire::CanonicalPluginProgress {
                operation: progress.operation,
                step: progress.step,
                total: progress.total,
                stage: progress.stage.clone(),
            },
        ),
        ServerEventKind::SteerApplied(applied) => event_payload(
            CanonicalEvent::UserInputAccepted,
            norte_code_wire::CanonicalUserInputAccepted {
                ids: applied.ids.clone(),
                messages: applied.messages.clone(),
            },
        ),
        ServerEventKind::ModelChanged(changed) => event_payload(
            CanonicalEvent::AgentChanged,
            norte_code_wire::CanonicalAgentChanged {
                change: norte_code_wire::AgentChange::ModelChanged,
                provider: Some(changed.provider.clone()),
                model: Some(changed.model.clone()),
                details: None,
            },
        ),
        ServerEventKind::ModelQueued(changed) => event_payload(
            CanonicalEvent::AgentChanged,
            norte_code_wire::CanonicalAgentChanged {
                change: norte_code_wire::AgentChange::ModelQueued,
                provider: Some(changed.provider.clone()),
                model: Some(changed.model.clone()),
                details: None,
            },
        ),
        ServerEventKind::ReasoningDowngraded(downgraded) => event_payload(
            CanonicalEvent::AgentChanged,
            norte_code_wire::CanonicalAgentChanged {
                change: norte_code_wire::AgentChange::ReasoningDowngraded,
                provider: None,
                model: None,
                details: Some(norte_code_wire::AgentChangeDetails::ReasoningDowngraded(
                    norte_code_wire::ReasoningDowngradedEvent {
                        from: downgraded.from.clone(),
                        to: downgraded.to.clone(),
                        reason: downgraded.reason.clone(),
                    },
                )),
            },
        ),
        ServerEventKind::CatalogUpdated(updated) => event_payload(
            CanonicalEvent::AgentChanged,
            norte_code_wire::CanonicalAgentChanged {
                change: norte_code_wire::AgentChange::CatalogUpdated,
                provider: None,
                model: None,
                details: Some(norte_code_wire::AgentChangeDetails::CatalogUpdated(
                    norte_code_wire::CatalogUpdatedDetails {
                        models: updated.models,
                    },
                )),
            },
        ),
        ServerEventKind::SecretSaved(saved) => event_payload(
            CanonicalEvent::AgentChanged,
            norte_code_wire::CanonicalAgentChanged {
                change: norte_code_wire::AgentChange::SecretSaved,
                provider: Some(saved.provider.clone()),
                model: None,
                details: None,
            },
        ),
        ServerEventKind::SecretDeleted(deleted) => event_payload(
            CanonicalEvent::AgentChanged,
            norte_code_wire::CanonicalAgentChanged {
                change: norte_code_wire::AgentChange::SecretDeleted,
                provider: Some(deleted.provider.clone()),
                model: None,
                details: None,
            },
        ),
        ServerEventKind::CatalogDetail(detail) => event_payload(
            CanonicalEvent::AgentCatalog {
                kind: CatalogKind::Providers,
            },
            norte_code_wire::CanonicalAgentCatalog {
                entries: norte_code_wire::CatalogDetailPayload {
                    providers: detail.providers.clone(),
                    models: detail.models.clone(),
                },
            },
        ),
        ServerEventKind::PlanList(listed) => event_payload(
            CanonicalEvent::AgentCatalog {
                kind: CatalogKind::Plans,
            },
            norte_code_wire::CanonicalAgentCatalog {
                entries: listed.plans.clone(),
            },
        ),
        ServerEventKind::ModelList(listed) => event_payload(
            CanonicalEvent::AgentCatalog {
                kind: CatalogKind::Models,
            },
            norte_code_wire::CanonicalAgentCatalog {
                entries: listed.models.clone(),
            },
        ),
        ServerEventKind::SkillList(listed) => event_payload(
            CanonicalEvent::AgentCatalog {
                kind: CatalogKind::Skills,
            },
            norte_code_wire::CanonicalAgentCatalog {
                entries: norte_code_wire::SkillCatalogEntries {
                    skills: listed.skills.clone(),
                    warnings: listed.warnings.clone(),
                },
            },
        ),
        ServerEventKind::SkillsUpdated(updated) => event_payload(
            CanonicalEvent::AgentChanged,
            norte_code_wire::CanonicalAgentChanged {
                change: norte_code_wire::AgentChange::SkillsUpdated,
                provider: None,
                model: None,
                details: Some(norte_code_wire::AgentChangeDetails::SkillsUpdated(
                    norte_code_wire::SkillsUpdatedDetails {
                        skills: updated.skills,
                    },
                )),
            },
        ),
        ServerEventKind::RetryScheduled(scheduled) => event_payload(
            CanonicalEvent::ProviderRetry,
            norte_code_wire::CanonicalProviderRetry {
                turn: scheduled.turn,
                state: norte_code_wire::CanonicalRetryState::Scheduled,
                attempt: scheduled.attempt,
                delay_ms: Some(scheduled.delay_ms),
                reason: Some(scheduled.reason.clone()),
            },
        ),
        ServerEventKind::RetryStarted(started) => event_payload(
            CanonicalEvent::ProviderRetry,
            norte_code_wire::CanonicalProviderRetry {
                turn: started.turn,
                state: norte_code_wire::CanonicalRetryState::Started,
                attempt: started.attempt,
                delay_ms: None,
                reason: None,
            },
        ),
        ServerEventKind::Error(error) => event_payload(
            CanonicalEvent::Error,
            norte_code_wire::CanonicalError {
                code: error.code,
                message: error.message.clone(),
            },
        ),
        ServerEventKind::Telemetry(telemetry) => event_payload(
            CanonicalEvent::ServiceData {
                kind: norte_code_wire::ServiceDataKind::Telemetry,
            },
            norte_code_wire::CanonicalServiceData {
                data: telemetry.records.clone(),
            },
        ),
        ServerEventKind::TelemetryOverview(overview) => event_payload(
            CanonicalEvent::ServiceData {
                kind: norte_code_wire::ServiceDataKind::TelemetryOverview,
            },
            norte_code_wire::CanonicalServiceData {
                data: overview.overview.clone(),
            },
        ),
        ServerEventKind::ToolList(listed) => event_payload(
            CanonicalEvent::ServiceData {
                kind: norte_code_wire::ServiceDataKind::ToolList,
            },
            norte_code_wire::CanonicalServiceData {
                data: listed.tools.clone(),
            },
        ),
        ServerEventKind::McpList(listed) => event_payload(
            CanonicalEvent::ServiceData {
                kind: norte_code_wire::ServiceDataKind::McpList,
            },
            norte_code_wire::CanonicalServiceData {
                data: norte_code_wire::McpListData {
                    servers: listed.servers.clone(),
                    failures: listed.failures.clone(),
                },
            },
        ),
        ServerEventKind::SessionExportReady(ready) => event_payload(
            CanonicalEvent::SessionExportReady,
            norte_code_wire::SessionExportReady {
                export_id: ready.export_id.clone(),
                bundle: ready.bundle.clone(),
            },
        ),
        ServerEventKind::ImportResult(imported) => event_payload(
            CanonicalEvent::ImportResult,
            norte_code_wire::ImportResult {
                session_id: imported.session_id.clone(),
                id_map: imported.id_map.clone(),
            },
        ),
        ServerEventKind::ChildSessionStarted(started) => event_payload(
            CanonicalEvent::ChildSessionStarted,
            norte_code_wire::CanonicalChildSessionStarted {
                child_session_id: started.child_session_id.clone(),
                agent_id: started.agent_id.clone(),
                tool_call_id: started.tool_call_id.clone(),
                lifetime: started.lifetime,
                task_summary: started.task_summary.clone(),
            },
        ),
        ServerEventKind::ChildSessionUpdated(updated) => event_payload(
            CanonicalEvent::ChildSessionUpdated,
            norte_code_wire::CanonicalChildSessionUpdated {
                child_session_id: updated.child_session_id.clone(),
                state: updated.state,
                phase: updated.phase,
                reason: updated.reason,
                result: updated.result.clone(),
                output_schema_valid: Some(updated.output_schema_valid.unwrap_or(false)),
            },
        ),
        ServerEventKind::DelegatorStateChanged(changed) => event_payload(
            CanonicalEvent::DelegatorStateChanged,
            norte_code_wire::CanonicalDelegatorStateChanged {
                child_session_id: changed.child_session_id.clone(),
                delegator_suspended: changed.delegator_suspended,
                by: Some(changed.by.clone().unwrap_or_default()),
                queued_messages: Some(changed.queued_messages.unwrap_or(0)),
            },
        ),
        ServerEventKind::MediaPartCompleted(completed) => event_payload(
            CanonicalEvent::MediaPartCompleted,
            norte_code_wire::MediaPartCompleted {
                turn: completed.turn,
                index: completed.index,
                media: completed.media.clone(),
            },
        ),
        ServerEventKind::HistoryPage(page) => event_payload(CanonicalEvent::HistoryPage, page),
        ServerEventKind::HistoryRewound(rewound) => event_payload(
            CanonicalEvent::HistoryRewound,
            norte_code_wire::CanonicalHistoryRewound {
                to_turn_id: rewound.to_turn_id.clone(),
                inclusive: rewound.inclusive,
                rewound_turn_ids: rewound.rewound_turn_ids.clone(),
                side_effects: rewound.side_effects.clone(),
                workspace_restored: rewound.workspace_restored,
            },
        ),
        ServerEventKind::OutputPartStarted(started) => event_payload(
            CanonicalEvent::OutputPartStarted,
            norte_code_wire::CanonicalOutputPartStarted {
                turn: started.turn,
                part_id: started.part_id.clone(),
                index: started.index,
                modality: started.modality,
                mime_type: started.mime_type.clone(),
                streamed: started.streamed,
                bytes_expected: started.bytes_expected,
            },
        ),
        ServerEventKind::OutputPartFinished(finished) => event_payload(
            CanonicalEvent::OutputPartFinished,
            norte_code_wire::CanonicalOutputPartFinished {
                turn: finished.turn,
                part_id: finished.part_id.clone(),
                index: finished.index,
                modality: finished.modality,
                bytes: finished.bytes,
                sha256: finished.sha256.clone(),
                blob: finished.blob.clone(),
                error: finished.error.clone(),
            },
        ),
    }
}

/// The wire turn state a client attached mid-turn is told about.
fn active_turn_state(
    phase: norte_code_wire::ActiveTurnPhase,
) -> norte_code_wire::CanonicalTurnState {
    use norte_code_wire::ActiveTurnPhase;
    match phase {
        ActiveTurnPhase::Accepted => norte_code_wire::CanonicalTurnState::Queued,
        ActiveTurnPhase::CallingProvider => norte_code_wire::CanonicalTurnState::CallingProvider,
        ActiveTurnPhase::Reasoning => norte_code_wire::CanonicalTurnState::Reasoning,
        ActiveTurnPhase::Responding => norte_code_wire::CanonicalTurnState::Responding,
        ActiveTurnPhase::PreparingTool => norte_code_wire::CanonicalTurnState::PreparingTool,
        ActiveTurnPhase::ExecutingTool => norte_code_wire::CanonicalTurnState::ExecutingTool,
        ActiveTurnPhase::Compacting => norte_code_wire::CanonicalTurnState::Compacting,
        ActiveTurnPhase::Retrying => norte_code_wire::CanonicalTurnState::Retrying,
    }
}

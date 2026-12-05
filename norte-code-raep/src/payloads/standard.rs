use norte_code_wire::ServerEventKind;
use serde_json::Value;

#[allow(clippy::wildcard_imports)]
use super::*;

#[allow(clippy::too_many_lines)]
pub(crate) fn standard_event_payload(kind: &ServerEventKind) -> Option<Value> {
    match kind {
        ServerEventKind::TurnStarted { .. } => Some(payload(TurnStateChanged {
            state: TurnState::CallingProvider,
            stop_reason: None,
            usage: None,
            error: None,
        })),
        ServerEventKind::Delta(delta_event) => {
            let (text, index, channel) = match &delta_event.delta {
                Delta::Text { index, text } | Delta::Refusal { index, text } => {
                    (text.clone(), *index, TokenChannel::Text)
                }
                Delta::Reasoning { index, text } => (text.clone(), *index, TokenChannel::Reasoning),
                Delta::ToolArguments {
                    index, arguments, ..
                } => (arguments.clone(), *index, TokenChannel::ToolArguments),
                Delta::Media { index, .. } => (String::new(), *index, TokenChannel::Text),
            };
            Some(payload(TokenDelta {
                delta: text,
                index: u64::from(index),
                channel,
            }))
        }
        ServerEventKind::ToolStarted(started) => {
            let arguments = started
                .arguments
                .as_ref()
                .and_then(|arguments| arguments.as_object())
                .cloned()
                .unwrap_or_default();
            let executor = if started.origin.is_some() {
                norte_code_wire::ToolExecutor::Plugin
            } else {
                norte_code_wire::ToolExecutor::Server
            };
            Some(payload(ToolStarted {
                tool_call_id: started.call_id.clone(),
                tool_name: started.tool.clone(),
                arguments: Value::Object(arguments),
                source: started.source.clone(),
                origin: started.origin.clone(),
                executor,
                attempt: 1,
            }))
        }
        ServerEventKind::ToolFinished(finished) => {
            let status = ToolStatus::from_outcome(finished.detached, finished.is_error);
            let summary = finished
                .error
                .clone()
                .or_else(|| finished.output.clone())
                .unwrap_or_default();
            Some(payload(ToolFinished {
                tool_call_id: finished.call_id.clone(),
                tool_name: finished.tool.clone(),
                status,
                duration_ms: Some(finished.duration_ms),
                result_summary: Some(summary),
                result_truncated: finished.truncated,
            }))
        }
        ServerEventKind::ToolOutput(output) => Some(payload(ToolOutput {
            tool_call_id: output.call_id.clone(),
            tool_name: output.tool.clone(),
            stream: output.stream,
            delta: output.text.clone(),
            index: 0,
        })),
        ServerEventKind::JobStarted(started) => Some(payload(JobStarted {
            job_id: started.job_id.clone(),
            tool_call_id: started.tool_call_id.clone(),
            command: started.command.clone(),
            detached: true,
            started_at: started.started_at,
            limits: Some(started.limits.clone()),
        })),
        ServerEventKind::JobProgressDelta(progress) => Some(payload(JobProgress {
            stream: progress.stream,
            delta: progress.delta.clone(),
            index: progress.index,
        })),
        ServerEventKind::JobFinished(finished) => {
            let new_turn_id = finished.new_turn_id.map(|turn| turn.to_string());
            let injected_into_turn_id = finished.injected_into_turn_id.map(|turn| turn.to_string());
            Some(crate::host::job_finished_payload(
                &finished.job,
                finished.triggered_new_turn,
                new_turn_id.as_deref(),
                injected_into_turn_id.as_deref(),
            ))
        }
        // RAEP `TurnStateChanged` carries only `state` and `stop_reason`;
        // `phase`/`committed` are NorteCode's own and travel in the
        // compatibility extension (see `canonical_event_payload`), never
        // smuggled into the canonical payload.
        ServerEventKind::TurnFinished { .. } => Some(payload(TurnStateChanged {
            state: TurnState::Completed,
            stop_reason: Some(StopReason::EndTurn),
            usage: None,
            error: None,
        })),
        ServerEventKind::TurnStopped(stopped) => {
            Some(payload(match TurnStop::of(&stopped.reason) {
                TurnStop::Cancelled => TurnStateChanged {
                    state: TurnState::Cancelled,
                    stop_reason: Some(StopReason::Cancelled),
                    usage: None,
                    error: None,
                },
                TurnStop::Failed => TurnStateChanged {
                    state: TurnState::Failed,
                    stop_reason: Some(StopReason::Error),
                    usage: None,
                    error: Some(ErrorPayload {
                        code: "INTERNAL".to_owned(),
                        message: format!("turn stopped: {}", stopped.reason),
                        retryable: Some(false),
                        details: None,
                    }),
                },
            }))
        }
        ServerEventKind::JobList(listed) => {
            let jobs = listed
                .jobs
                .iter()
                .map(|job| {
                    let command = if job.script.is_empty() {
                        job.label.clone()
                    } else {
                        job.script.clone()
                    };
                    norte_code_wire::JobEntry {
                        job_id: job.id.clone(),
                        command,
                        status: crate::host::job_status(job),
                        exit_code: job.exit_code,
                    }
                })
                .collect::<Vec<_>>();
            Some(payload(norte_code_wire::JobList { jobs }))
        }
        ServerEventKind::MessageReplayed(replayed) => {
            let kind = match replayed.kind {
                norte_code_wire::ReplayedKind::Text => replayed.role.history_label(),
                norte_code_wire::ReplayedKind::Reasoning => "reasoning",
                norte_code_wire::ReplayedKind::ToolCall => "tool_call",
                norte_code_wire::ReplayedKind::ToolResult => "tool_result",
                norte_code_wire::ReplayedKind::Refusal => "refusal",
            };
            Some(payload(HistoryPage {
                items: vec![HistoryItem {
                    id: replayed.index.to_string(),
                    kind: kind.to_owned(),
                    content: payload(HistoryContent {
                        role: replayed.role,
                        content: &replayed.text,
                    }),
                    created_at: 0,
                }],
                next: None,
            }))
        }
        ServerEventKind::Error(error) => Some(payload(ErrorPayload {
            code: match serde_json::to_value(error.code)
                .and_then(|value| serde_json::from_value::<String>(value.clone()))
            {
                Ok(text) => text,
                Err(_) => "INTERNAL".to_owned(),
            },
            message: error.message.clone(),
            retryable: Some(false),
            details: None,
        })),
        ServerEventKind::InputAccepted(accepted) => Some(payload(UserInputAcceptedPayload {
            turn_id: &accepted.turn_id,
            origin: OriginPayload {
                kind: OriginKind::User,
                user_id: None,
                display_name: None,
            },
            content: Vec::new(),
            position: accepted.queued.then_some(1),
            replaces_turn_id: None,
        })),
        ServerEventKind::SteerApplied(applied) => {
            let mut content = Vec::with_capacity(applied.messages.len());
            for text in &applied.messages {
                content.push(AcceptedPart {
                    kind: AcceptedContentKind::Text,
                    text,
                });
            }
            Some(payload(UserInputAcceptedPayload {
                turn_id: applied.ids.first().map_or("", String::as_str),
                origin: OriginPayload {
                    kind: OriginKind::User,
                    user_id: None,
                    display_name: None,
                },
                content,
                position: None,
                replaces_turn_id: None,
            }))
        }
        // Notifications the spec asks for as events, mapped from the
        // service's own events. Output parts are emitted by the host after it
        // stores `MediaPartCompleted`; `ProviderRetry`, `QuotaWarning`,
        // `ServerDraining` and `Presence` have no service-side source yet.
        ServerEventKind::BudgetWarning(warning) => Some(payload(BudgetNotice {
            scope: warning.scope.into(),
            metric: warning.unit,
            used: warning.spent,
            limit: warning.limit,
            action: None,
        })),
        ServerEventKind::BudgetExceeded(exceeded) => Some(payload(BudgetNotice {
            scope: exceeded.scope.into(),
            metric: exceeded.unit,
            used: exceeded.spent,
            limit: exceeded.limit,
            action: Some(exceeded.action),
        })),
        ServerEventKind::RetryStarted(started) => Some(payload(RetryStartedPayload {
            turn_id: started.turn,
            attempt: started.attempt,
        })),
        ServerEventKind::RetryScheduled(scheduled) => Some(payload(RetryScheduledPayload {
            turn_id: scheduled.turn,
            attempt: scheduled.attempt,
            delay_ms: scheduled.delay_ms,
            reason: &scheduled.reason,
        })),
        ServerEventKind::CompactionFinished(finished) => {
            if finished.compacted {
                Some(payload(CompactionFinished {
                    trigger: norte_code_wire::CompactionTrigger::Auto,
                    summary: finished.summary.clone(),
                    error: finished.error.clone(),
                    compacted: Some(true),
                }))
            } else {
                None
            }
        }
        ServerEventKind::SessionStats(stats) => Some(payload(SessionStatsEvent {
            input_tokens: stats.input_tokens,
            output_tokens: stats.output_tokens,
            cache_read_tokens: stats.cache_read_tokens,
            cache_write_tokens: stats.cache_write_tokens,
            cost_usd: stats.cost_usd,
            requests: stats.requests,
            context_used: stats.context_used,
            context_window: stats.context_window,
        })),
        ServerEventKind::SessionTodos(todos) => Some(payload(SessionTodosEvent {
            todos: todos.todos.clone(),
        })),
        ServerEventKind::ModelChanged(changed) => Some(payload(AgentChanged {
            from_agent: norte_code_wire::AgentRef::default(),
            to_agent: norte_code_wire::AgentRef {
                id: changed.provider.clone(),
                version: changed.model.clone(),
            },
        })),
        ServerEventKind::ModelQueued(changed) => Some(payload(AgentChanged {
            from_agent: norte_code_wire::AgentRef::default(),
            to_agent: norte_code_wire::AgentRef {
                id: changed.provider.clone(),
                version: changed.model.clone(),
            },
        })),
        ServerEventKind::ReasoningDowngraded(downgraded) => {
            Some(payload(ReasoningDowngradedEvent {
                from: downgraded.from.clone(),
                to: downgraded.to.clone(),
                reason: downgraded.reason.clone(),
            }))
        }
        ServerEventKind::JobsStopped(stopped) => Some(payload(JobsStoppedEvent {
            stopped: stopped.stopped,
        })),
        ServerEventKind::ChildSessionStarted(started) => Some(payload(ChildSessionStarted {
            child_session_id: started.child_session_id.clone(),
            agent_id: started.agent_id.clone(),
            tool_call_id: started.tool_call_id.clone(),
            lifetime: started.lifetime.clone(),
            task_summary: started.task_summary.clone(),
        })),
        ServerEventKind::ChildSessionUpdated(updated) => Some(payload(ChildSessionUpdated {
            child_session_id: updated.child_session_id.clone(),
            state: updated.state,
            reason: updated.reason.clone(),
            result: updated.result.clone(),
            output_schema_valid: updated.output_schema_valid,
        })),
        ServerEventKind::DelegatorStateChanged(changed) => Some(payload(DelegatorStateChanged {
            child_session_id: changed.child_session_id.clone(),
            delegator_suspended: changed.delegator_suspended,
            by: changed.by.clone(),
            queued_messages: changed.queued_messages,
        })),
        _ => None,
    }
}

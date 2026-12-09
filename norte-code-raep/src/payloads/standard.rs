use norte_code_wire::ServerEventKind;
use serde_json::Value;

#[allow(clippy::wildcard_imports)]
use super::*;

#[allow(clippy::too_many_lines)]
pub(crate) fn standard_event_payload(kind: &ServerEventKind) -> Option<Value> {
    match kind {
        // The turn has begun to be processed, but the provider has not
        // produced anything yet: `STARTED` says exactly that, while
        // `CALLING_PROVIDER` would claim a generation that has not started.
        ServerEventKind::TurnStarted { .. } => Some(payload(TurnStateChanged {
            state: TurnState::Started,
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
        ServerEventKind::JobStarted(started) => Some(payload(started.clone())),
        ServerEventKind::JobProgressDelta(progress) => {
            Some(payload(norte_code_wire::JobProgressDelta {
                job_id: progress.job_id.clone(),
                stream: progress.stream,
                delta: progress.delta.clone(),
                index: progress.index,
            }))
        }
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
        ServerEventKind::TurnFinished(done) => Some(payload(TurnStateChanged {
            state: if done.cancelled {
                TurnState::Cancelled
            } else {
                TurnState::Completed
            },
            stop_reason: Some(if done.cancelled {
                StopReason::Cancelled
            } else {
                StopReason::EndTurn
            }),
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
        ServerEventKind::JobList(listed) => Some(payload(norte_code_wire::JobList {
            jobs: listed.jobs.clone(),
        })),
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
                    content: payload(norte_code_wire::HistoryContentDetails {
                        role: replayed.role,
                        content: replayed.text.clone(),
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
        ServerEventKind::InputAccepted(accepted) => {
            Some(payload(norte_code_wire::UserInputAccepted {
                turn_id: accepted.turn_id.clone(),
                origin: norte_code_wire::Origin {
                    kind: norte_code_wire::OriginKind::User,
                    user_id: None,
                    display_name: None,
                },
                content: Vec::new(),
                position: accepted.queued.then_some(1),
                replaces_turn_id: None,
            }))
        }
        ServerEventKind::SteerApplied(applied) => {
            let turn_id = applied.ids.first()?;
            let mut content = Vec::with_capacity(applied.messages.len());
            for text in &applied.messages {
                content.push(norte_code_wire::AcceptedContentPart {
                    kind: norte_code_wire::Modality::Text,
                    text: Some(text.clone()),
                    source: None,
                    mime_type: None,
                    alt: None,
                    detail: None,
                    name: None,
                    pages: None,
                    duration_ms: None,
                    transcript: None,
                });
            }
            Some(payload(norte_code_wire::UserInputAccepted {
                turn_id: turn_id.clone(),
                origin: norte_code_wire::Origin {
                    kind: norte_code_wire::OriginKind::User,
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
        ServerEventKind::RetryStarted(started) => Some(payload(norte_code_wire::RetryStarted {
            turn: started.turn,
            attempt: started.attempt,
        })),
        ServerEventKind::RetryScheduled(scheduled) => {
            Some(payload(norte_code_wire::RetryScheduled {
                turn: scheduled.turn,
                attempt: scheduled.attempt,
                delay_ms: scheduled.delay_ms,
                reason: scheduled.reason.clone(),
            }))
        }
        ServerEventKind::CompactionFinished(finished) => {
            if finished.compacted {
                Some(payload(CompactionFinished {
                    trigger: norte_code_wire::CompactionCause::Automatic,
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
            lifetime: started.lifetime,
            task_summary: started.task_summary.clone(),
        })),
        ServerEventKind::ChildSessionUpdated(updated) => Some(payload(ChildSessionUpdated {
            child_session_id: updated.child_session_id.clone(),
            state: updated.state,
            phase: updated.phase,
            reason: updated.reason,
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

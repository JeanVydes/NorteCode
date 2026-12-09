//! Mapping one engine event onto the wire and settling what it cost.

use chrono::Utc;
use norte::FinishReason;
use norte::domain::part::Part;
use std::collections::HashMap;

use crate::runtime::EngineEvent;
use norte_code_core::costs::CostRecord;
use norte_code_core::request_record::RequestStatus;
use norte_code_wire::{ServerEvent, ServerEventKind};

use super::context::TurnContext;
use super::parts::is_detached;
use crate::service::compaction_mechanism::used_context;
use crate::service::mapping::{
    ToolResultText, call_arguments, emit, reported_cost, request_metrics, shorten_tool_output,
    stream_label, to_delta, to_usage, tool_result_index,
};
use crate::service::tooling::output_text;

use crate::service::{Service, Stats};

impl Service {
    /// Maps one engine event and answers whether to keep going (the client is
    /// still reading).
    #[allow(clippy::too_many_lines)]
    pub(super) async fn handle(
        &self,
        ctx: &mut TurnContext<'_>,
        event: &EngineEvent,
        tool_results: &mut Option<HashMap<String, ToolResultText>>,
    ) -> bool {
        let (engine, request_id, key, nid, tx, gate) = (
            ctx.engine,
            ctx.request_id,
            ctx.key,
            ctx.nid,
            ctx.tx,
            ctx.gate,
        );
        // The provider's phase is reported from the event that proves it: a
        // delta says what is being produced, a tool event says the provider is
        // done or back. A phase that has not changed is not emitted again.
        // Reported before the stats are borrowed for the rest of the event.
        if let Some(phase) = turn_phase(event) {
            let turn = self.active_turn(ctx.key);
            let session_phase = session_phase(phase);
            let changed = turn.is_some()
                && self
                    .sessions
                    .read(ctx.key, |record| record.phase() != session_phase)
                    .unwrap_or(true);
            if let Some(turn) = turn
                && changed
                && ctx
                    .tx
                    .send(ServerEvent::new(
                        ctx.request_id,
                        Some(ctx.key.clone()),
                        ServerEventKind::TurnPhase(norte_code_wire::TurnPhase { turn, phase }),
                    ))
                    .await
                    .is_ok()
            {
                self.set_phase(ctx.key, session_phase).await;
            }
        }
        let stats = &mut *ctx.stats;
        let kind = match event {
            EngineEvent::StreamDelta { delta, .. } => to_delta(delta).map(|delta| {
                ServerEventKind::Delta(norte_code_wire::DeltaEvent {
                    turn: stats.turn,
                    delta,
                })
            }),
            EngineEvent::PartCompleted {
                index,
                part: Part::Media(media),
                ..
            } => crate::service::media_wire::media_part(media).map(|media| {
                ServerEventKind::MediaPartCompleted(norte_code_wire::MediaPartCompleted {
                    turn: stats.turn,
                    index: *index,
                    media,
                })
            }),
            // A tool that streams reports as it reads. It rides the same
            // channel as the call's own events, so the client sees the output
            // arrive instead of waiting for the call to finish.
            EngineEvent::ToolOutput {
                call_id,
                tool,
                stream,
                bytes,
                last,
                ..
            } => {
                let text = String::from_utf8_lossy(bytes).into_owned();
                Some(ServerEventKind::ToolOutput(
                    norte_code_wire::ToolOutputEvent {
                        turn: stats.turn,
                        call_id: call_id.to_string(),
                        tool: tool.to_string(),
                        stream: stream_label(*stream),
                        // The tool redacted before it stored the bytes; the lossy
                        // conversion is for a chunk that splits a code point, which
                        // the reader already avoids by cutting on character
                        // boundaries.
                        text,
                        last: *last,
                    },
                ))
            }
            EngineEvent::ToolCallStarted { call_id, tool, .. } => {
                let arguments = if let Some(arguments) = self.activity.started(call_id) {
                    Some(arguments)
                } else {
                    call_arguments(engine, nid, *call_id).await
                };
                let source = self.activity.source(call_id);
                let origin = self
                    .plugin_tool_origin(tool.as_str())
                    .map(|plugin| norte_code_wire::payload::PluginToolOrigin { plugin });
                Some(ServerEventKind::ToolStarted(
                    norte_code_wire::ToolStartedEvent {
                        turn: stats.turn,
                        call_id: call_id.to_string(),
                        tool: tool.to_string(),
                        arguments,
                        source,
                        origin,
                    },
                ))
            }
            EngineEvent::ToolCallFinished {
                call_id,
                tool,
                is_error,
                duration_ms,
                ..
            } => {
                self.effects
                    .finished(nid, *call_id, tool.as_str(), *is_error)
                    .await;
                let recorded = self.activity.finished(call_id);
                let fallback = if recorded.as_ref().and_then(output_text).is_none() {
                    if tool_results.is_none() {
                        *tool_results = tool_result_index(engine, nid).await;
                    }
                    tool_results
                        .as_ref()
                        .and_then(|results| results.get(&call_id.to_string()))
                        .filter(|result| result.is_error == *is_error)
                        .map(|result| result.text.clone())
                } else {
                    None
                };
                let error = if *is_error {
                    if let Some(text) = recorded.as_ref().and_then(output_text) {
                        Some(text)
                    } else {
                        fallback.clone()
                    }
                } else {
                    None
                };
                let (output, truncated) = if *is_error {
                    (None, false)
                } else {
                    let text = recorded.as_ref().and_then(output_text).or(fallback);
                    text.map_or((None, false), |text| {
                        let limit = self.config().tools.verbose_tool_output_chars;
                        let (text, truncated) = shorten_tool_output(text, limit);
                        (Some(text), truncated)
                    })
                };
                // A detached call is an error and not a failure, and only the
                // result knows which: its structured form says `code: detached`.
                let detached = recorded.as_ref().is_some_and(is_detached);
                // The task list is the model's, written through `todo`, and a
                // client that only hears about it on the next replay shows it
                // late: after the person switches sessions and comes back.
                // Sending the list with the call that changed it puts it on
                // screen at the moment the model writes it.
                if tool.as_str() == "todo" {
                    let todos = self.todo.list(Some(nid));
                    if !todos.is_empty()
                        && !emit(
                            tx,
                            ServerEvent::new(
                                request_id,
                                Some(key.clone()),
                                ServerEventKind::SessionTodos(norte_code_wire::SessionTodosEvent {
                                    todos: todos.clone(),
                                }),
                            ),
                        )
                        .await
                    {
                        return false;
                    }
                }
                Some(ServerEventKind::ToolFinished(
                    norte_code_wire::ToolFinishedEvent {
                        turn: stats.turn,
                        call_id: call_id.to_string(),
                        tool: tool.to_string(),
                        is_error: *is_error,
                        error,
                        output,
                        truncated,
                        detached,
                        duration_ms: *duration_ms,
                    },
                ))
            }
            EngineEvent::CommitSucceeded { version, .. } => {
                Some(ServerEventKind::Committed(norte_code_wire::Committed {
                    turn: stats.turn,
                    version: *version,
                }))
            }
            EngineEvent::RequestReconstructed { .. } => {
                // The summary waits for the commit, but the eager gate has to
                // see the context this request is about to carry before it is
                // sent; this event is the last point at which it can.
                if let Some(gate) = gate
                    && let Ok(history) = engine.history(nid).await
                {
                    gate.update(used_context(&history));
                }
                None
            }
            EngineEvent::TurnStopped { reason, .. } => {
                Some(ServerEventKind::TurnStopped(norte_code_wire::TurnStopped {
                    reason: reason.clone(),
                }))
            }
            EngineEvent::InterceptionApplied { messages, .. } => {
                // The engine applied the steering messages, so the durable copy
                // in the session is no longer pending.
                let applied = self.steering.applied(nid, *messages);
                let ids: Vec<String> = applied.iter().map(|steered| steered.id.clone()).collect();
                // The text travels with the ids so a client can print what
                // reached the request, which for a message the human did not
                // type (a finished job's report) is the only way to see it.
                let texts: Vec<String> =
                    applied.iter().map(|steered| steered.text.clone()).collect();
                self.clear_applied_steers(key, &applied).await;
                Some(ServerEventKind::SteerApplied(
                    norte_code_wire::SteerApplied {
                        ids,
                        messages: texts,
                    },
                ))
            }
            EngineEvent::PluginMessageInjected {
                plugin_id,
                call_id,
                parts,
                ..
            } => Some(ServerEventKind::PluginMessageInjected(
                norte_code_wire::PluginMessageInjected {
                    plugin_id: plugin_id.clone(),
                    call_id: call_id.to_string(),
                    parts: *parts,
                },
            )),
            EngineEvent::PluginMessageRejected {
                plugin_id,
                call_id,
                reason,
                ..
            } => Some(ServerEventKind::PluginMessageRejected(
                norte_code_wire::PluginMessageRejected {
                    plugin_id: plugin_id.clone(),
                    call_id: call_id.to_string(),
                    reason: *reason,
                },
            )),
            _ => None,
        };
        if let Some(kind) = kind {
            return emit(tx, ServerEvent::new(request_id, Some(key.clone()), kind)).await;
        }
        true
    }

    /// Reports every model request committed since the last look.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn settle(&self, ctx: &mut TurnContext<'_>) -> bool {
        let (engine, request_id, key, nid, tx, gate) = (
            ctx.engine,
            ctx.request_id,
            ctx.key,
            ctx.nid,
            ctx.tx,
            ctx.gate,
        );
        let stats = &mut *ctx.stats;
        let Ok(history) = engine.history(nid).await else {
            return true;
        };
        if let Some(gate) = gate {
            gate.update(used_context(&history));
        }
        for record in self.telemetry_for(key, nid) {
            if record.status == RequestStatus::Ok {
                // The telemetry waits for the message it belongs to: the
                // provider answered before the message was committed.
                stats.pending.push_back(record);
            } else {
                self.record_request(key, &record).await;
            }
        }
        for message in history.iter().skip(stats.billed) {
            let Some(origin) = &message.origin else {
                continue;
            };
            accumulate_usage(stats, &origin.usage);
            let cost = reported_cost(&origin.usage);
            if let Some(cost) = cost {
                stats.cost += cost;
            } else {
                stats.unpriced = stats.unpriced.saturating_add(1);
            }
            // The last request's input tokens are the context: the whole
            // conversation goes again every time, so what it carried is what
            // the session holds.
            if let Some(input) = origin.usage.input_tokens {
                stats.context_used = input;
            }
            let record = CostRecord {
                session: key.to_string(),
                turn: stats.turn,
                index: stats.requests,
                model: origin.model.to_string(),
                input_tokens: origin.usage.input_tokens,
                output_tokens: origin.usage.output_tokens,
                reasoning_tokens: origin.usage.reasoning_tokens,
                cache_read_tokens: origin.usage.cache_read_tokens,
                cache_write_tokens: origin.usage.cache_write_tokens,
                cost_usd: cost,
                recorded_at: Utc::now(),
            };
            if let Err(error) = self.ledger.record_cost(&record).await {
                tracing::warn!(session = %key, %error, "could not record request cost");
            }
            let telemetry = take_for_message(&mut stats.pending, origin.request_digest)
                .unwrap_or_else(|| self.request_from_usage(key, nid, stats.turn, origin));
            let metrics = request_metrics(&telemetry);
            let mut record = telemetry.clone();
            // The waits the agent scheduled for this request, kept beside the
            // provider hint so a report can tell the two apart.
            crate::telemetry::extend_metadata(
                &mut record.metadata,
                [
                    (
                        crate::telemetry::metadata_key::RETRY_WAITS_MS,
                        serde_json::to_value(self.telemetry.take_retry_waits(nid))
                            .unwrap_or_default(),
                    ),
                    (
                        crate::telemetry::metadata_key::RETRY_WAITED_MS,
                        serde_json::to_value(self.telemetry.take_retry_waited(nid))
                            .unwrap_or_default(),
                    ),
                ],
            );
            self.record_request(key, &record).await;
            let event = ServerEvent::new(
                request_id,
                Some(key.clone()),
                ServerEventKind::RequestReconstructed(norte_code_wire::RequestReconstructed {
                    turn: stats.turn,
                    index: stats.requests,
                    usage: to_usage(&origin.usage),
                    cost_usd: cost,
                    truncated: matches!(origin.finish_reason, FinishReason::Length),
                    duration_ms: metrics.duration_ms,
                    first_token_ms: metrics.first_token_ms,
                    tokens_per_second: metrics.tokens_per_second,
                    cache_hit: metrics.cache_hit,
                    tools: metrics.tools,
                    provider: (!telemetry.provider.is_empty()).then(|| telemetry.provider.clone()),
                    model: (!telemetry.model.is_empty()).then(|| telemetry.model.clone()),
                }),
            );
            if !emit(tx, event).await {
                stats.billed = history.len();
                return false;
            }
        }
        stats.billed = history.len();
        true
    }
}

/// Takes the telemetry row that belongs to a committed message.
fn take_for_message(
    pending: &mut std::collections::VecDeque<norte_code_core::request_record::RequestRecord>,
    request_digest: Option<norte::id::Digest>,
) -> Option<norte_code_core::request_record::RequestRecord> {
    let digest = request_digest?.to_string();
    let position = pending.iter().position(|record| {
        record
            .metadata
            .get("request_digest")
            .and_then(serde_json::Value::as_str)
            == Some(digest.as_str())
    })?;
    pending.remove(position)
}

fn accumulate_usage(stats: &mut Stats, usage: &norte::Usage) {
    stats.requests = stats.requests.saturating_add(1);
    stats.input_tokens = stats
        .input_tokens
        .saturating_add(usage.input_tokens.unwrap_or(0));
    stats.output_tokens = stats
        .output_tokens
        .saturating_add(usage.output_tokens.unwrap_or(0));
    stats.cache_read_tokens = stats
        .cache_read_tokens
        .saturating_add(usage.cache_read_tokens.unwrap_or(0));
    stats.cache_write_tokens = stats
        .cache_write_tokens
        .saturating_add(usage.cache_write_tokens.unwrap_or(0));
}

#[cfg(test)]
#[path = "../../../tests/unit/service/turn_events.rs"]
mod tests;

/// The provider phase one engine event proves, when it proves one.
pub(crate) fn turn_phase(event: &EngineEvent) -> Option<norte_code_wire::TurnPhaseName> {
    use norte_code_wire::TurnPhaseName;
    match event {
        EngineEvent::StreamDelta { delta, .. } => Some(match delta {
            crate::runtime::StreamDelta::Reasoning { .. } => TurnPhaseName::Reasoning,
            crate::runtime::StreamDelta::ToolArguments { .. } => TurnPhaseName::PreparingTool,
            crate::runtime::StreamDelta::Text { .. } => TurnPhaseName::Responding,
            _ => return None,
        }),
        EngineEvent::ToolCallStarted { .. } => Some(TurnPhaseName::ExecutingTool),
        EngineEvent::ToolCallFinished { .. } => Some(TurnPhaseName::CallingProvider),
        _ => None,
    }
}

/// The session phase the provider's phase implies.
fn session_phase(phase: norte_code_wire::TurnPhaseName) -> norte_code_wire::Phase {
    use norte_code_wire::TurnPhaseName;
    match phase {
        TurnPhaseName::ExecutingTool
        | TurnPhaseName::PreparingTool
        | TurnPhaseName::AwaitingApproval => norte_code_wire::Phase::AwaitingTool,
        TurnPhaseName::Queued => norte_code_wire::Phase::Idle,
        TurnPhaseName::Started
        | TurnPhaseName::CallingProvider
        | TurnPhaseName::Reasoning
        | TurnPhaseName::Responding
        | TurnPhaseName::Compacting
        | TurnPhaseName::Retrying => norte_code_wire::Phase::Running,
    }
}

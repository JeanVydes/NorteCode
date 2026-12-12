//! Protocol mapping and usage metrics.

#[cfg(test)]
#[path = "../../tests/unit/service/mapping.rs"]
mod tests;

use std::collections::HashMap;
use std::time::Duration;

use crate::runtime::Harness;
use crate::runtime::StreamDelta;
use norte::ToolStream;
use norte::{CallId, ProviderErrorKind, SessionId, Usage};
use norte_code_config::RetryConfig;
use norte_code_core::store::StoreError;

use norte_code_wire::{Delta, ErrorCode, OutputStream, ServerEvent, ServerEventKind, SessionKey};
use tokio::sync::mpsc;

use super::EventStream;

/// A stream carrying one event.
pub(super) fn single(
    request_id: u64,
    session: Option<SessionKey>,
    kind: ServerEventKind,
) -> EventStream {
    Box::pin(futures_util::stream::once(async move {
        ServerEvent::new(request_id, session, kind)
    }))
}

/// Sends an event and reports whether the client is still reading.
pub(super) async fn emit(tx: &mpsc::Sender<ServerEvent>, event: ServerEvent) -> bool {
    tx.send(event).await.is_ok()
}

/// The provider-reported cost, in USD, when the payload carried one.
pub(super) fn reported_cost(usage: &Usage) -> Option<f64> {
    usage.vendor.get("cost").and_then(serde_json::Value::as_f64)
}

/// Per-request figures the telemetry layer measured.
pub(super) struct RequestMetrics {
    pub(super) duration_ms: u64,
    pub(super) first_token_ms: Option<u64>,
    pub(super) tokens_per_second: Option<f64>,
    pub(super) cache_hit: bool,
    pub(super) tools: Vec<String>,
}

pub(super) fn request_metrics(
    record: &norte_code_core::request_record::RequestRecord,
) -> RequestMetrics {
    RequestMetrics {
        duration_ms: record.duration_ms,
        first_token_ms: record.first_token_ms,
        tokens_per_second: tokens_per_second(record),
        cache_hit: record.cache_hit,
        tools: record.tool_calls.clone(),
    }
}

pub(super) fn tokens_per_second(
    record: &norte_code_core::request_record::RequestRecord,
) -> Option<f64> {
    token_rate(
        record.output_tokens,
        record.duration_ms,
        record.first_token_ms,
    )
}

#[allow(clippy::cast_precision_loss)]
pub(super) fn token_rate(
    output: Option<u64>,
    duration_ms: u64,
    first_token_ms: Option<u64>,
) -> Option<f64> {
    let output = output.filter(|tokens| *tokens > 0)?;
    let first = first_token_ms.unwrap_or(0);
    let generation = duration_ms.saturating_sub(first);
    // A provider that delivers the whole answer in one final chunk reports the
    // first and last token almost together. Dividing by that sliver would
    // produce absurd rates, so fall back to the whole request when the window
    // is too small to be meaningful.
    let window = if generation >= 50 {
        generation
    } else {
        duration_ms
    };
    if window == 0 {
        return None;
    }
    Some(output as f64 * 1_000.0 / window as f64)
}

pub(super) struct ToolResultText {
    pub(super) is_error: bool,
    pub(super) text: String,
}

/// Indexes committed tool results once, for fallback when the live activity
/// journal does not contain a result.
pub(super) async fn tool_result_index(
    engine: &Harness,
    session: SessionId,
) -> Option<HashMap<String, ToolResultText>> {
    let history = engine.history(session).await.ok()?;
    let mut results = HashMap::new();
    for message in history.iter().rev() {
        for part in &message.parts {
            if let norte::Part::ToolResult(result) = part {
                results
                    .entry(result.call_id.to_string())
                    .or_insert_with(|| ToolResultText {
                        is_error: result.is_error,
                        text: result
                            .parts
                            .iter()
                            .filter_map(norte::Part::as_text)
                            .collect::<Vec<_>>()
                            .join("\n"),
                    });
            }
        }
    }
    Some(results)
}

/// Shortens a tool result on a character boundary.
pub(super) fn shorten_tool_output(text: String, limit: usize) -> (String, bool) {
    if text.chars().count() <= limit {
        return (text, false);
    }
    let mut shortened: String = text.chars().take(limit).collect();
    shortened.push_str("\n… [truncated]");
    (shortened, true)
}

pub(super) fn to_usage(usage: &Usage) -> norte_code_wire::Usage {
    norte_code_wire::Usage {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        reasoning_tokens: usage.reasoning_tokens,
        cache_read_tokens: usage.cache_read_tokens,
        cache_write_tokens: usage.cache_write_tokens,
        cost_usd: reported_cost(usage),
        vendor: usage.vendor.clone(),
    }
}

/// The arguments a pending call would run with, for showing a human what they
/// are approving.
///
/// What the model wrote for a call, read back from the committed history.
///
/// Missing history is not an error: the fields that carry this are optional.
pub(super) async fn call_arguments(
    engine: &Harness,
    session: SessionId,
    call_id: CallId,
) -> Option<serde_json::Value> {
    let history = engine.history(session).await.ok()?;
    history
        .iter()
        .flat_map(|message| message.tool_calls())
        .find(|call| call.call_id == call_id)
        .map(|call| call.arguments.clone())
}

pub(super) fn to_phase(phase: crate::runtime::Phase) -> norte_code_wire::Phase {
    match phase {
        crate::runtime::Phase::Running => norte_code_wire::Phase::Running,
        crate::runtime::Phase::AwaitingTool => norte_code_wire::Phase::AwaitingTool,
        _ => norte_code_wire::Phase::Idle,
    }
}

/// Classifies an engine failure for the client.
///
/// A lost store race is not a provider error: the engine read version N, but
/// another writer committed N+1 before this turn did. The turn did not commit,
/// so the client should resume instead of resending its message.
pub(super) fn error_code(error: &norte::Error) -> ErrorCode {
    match error {
        norte::Error::Io(error)
            if let Some(store) = error
                .get_ref()
                .and_then(|cause| cause.downcast_ref::<StoreError>()) =>
        {
            match store {
                StoreError::Conflict { .. } => ErrorCode::Conflict,
                _ => ErrorCode::Internal,
            }
        }
        // A capability the model lacks is the request's fault, not the
        // provider's: the wire was never reached, and retrying it would spend
        // the same refusal again. Reporting it as `Provider` read as a flaky
        // vendor and hid the one thing worth acting on: the wrong model, or a
        // capability the host never declared.
        norte::Error::Capability { .. } => ErrorCode::Capability,
        norte::Error::InvalidInput(_) | norte::Error::InvalidId(_) => ErrorCode::InvalidRequest,
        _ => ErrorCode::Provider,
    }
}

/// Plans a bounded retry for a transient provider failure.
///
/// The wait is the provider's `retry_after` when it gave one, and otherwise a
/// capped exponential backoff. Permanent failures (quota, authentication,
/// malformed requests) return `None`: retrying them only spends more.
pub(super) fn retry_plan(
    error: &norte::Error,
    config: &RetryConfig,
    used: u32,
) -> Option<(Duration, String)> {
    if used >= config.max_attempts {
        return None;
    }
    let transient = matches!(
        error.provider_kind(),
        Some(
            ProviderErrorKind::RateLimited
                | ProviderErrorKind::ModelOverloaded
                | ProviderErrorKind::ServerError
                | ProviderErrorKind::Transport
        )
    );
    if !transient {
        return None;
    }
    let cap = Duration::from_millis(config.max_delay_ms);
    let delay = error.retry_after().map_or_else(
        || {
            let factor = 1u64.checked_shl(used.min(20)).unwrap_or(u64::MAX);
            Duration::from_millis(config.backoff_ms.saturating_mul(factor)).min(cap)
        },
        |after| after.min(cap),
    );
    Some((delay, error.to_string()))
}

/// The wire name of the stream a chunk came from.
pub(super) fn stream_label(stream: ToolStream) -> OutputStream {
    match stream {
        ToolStream::Stdout => OutputStream::Stdout,
        ToolStream::Stderr => OutputStream::Stderr,
        // `ToolStream` is `#[non_exhaustive]`: a stream added later is one this
        // client has no name for, and an unnamed one is better than a panic.
        _ => OutputStream::Other,
    }
}

pub(super) fn to_delta(delta: &StreamDelta) -> Option<Delta> {
    Some(match delta {
        StreamDelta::Text { index, text } => Delta::Text {
            index: *index,
            text: text.clone(),
        },
        StreamDelta::Reasoning { index, text } => Delta::Reasoning {
            index: *index,
            text: text.clone(),
        },
        StreamDelta::Refusal { index, text } => Delta::Refusal {
            index: *index,
            text: text.clone(),
        },
        StreamDelta::ToolArguments {
            index,
            call_id,
            arguments,
        } => Delta::ToolArguments {
            index: *index,
            call_id: call_id.to_string(),
            arguments: arguments.clone(),
        },
        StreamDelta::Media { index, bytes, last } => Delta::Media {
            index: *index,
            bytes: u64::try_from(*bytes).unwrap_or(u64::MAX),
            last: *last,
        },
        // Continuity, safety ratings and logprobs are not answer text; the TUI
        // has nothing to render for them.
        _ => return None,
    })
}

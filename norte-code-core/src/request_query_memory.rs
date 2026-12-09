//! Filtering, ordering and paging a request ledger in memory.
//!
//! A backend that cannot push a query down to its own storage uses this to
//! answer it the same way, so the result does not depend on the backend.

use crate::request_record::RequestRecord;
use norte_code_wire::request_query::Column;

/// Whether a record passes one filter.
#[must_use]
pub fn keeps(record: &RequestRecord, filter: &norte_code_wire::request_query::Filter) -> bool {
    use norte_code_wire::request_query::Match;
    let text = field_text(record, filter.column);
    let number = field_number(record, filter.column);
    match &filter.match_ {
        Match::Eq(value) => text.as_deref() == Some(value.as_str()) || number == value.parse().ok(),
        Match::Prefix(value) => text.as_deref().is_some_and(|text| text.starts_with(value)),
        Match::Contains(value) => text.as_deref().is_some_and(|text| text.contains(value)),
        Match::Min(value) => match (number, value.parse::<f64>()) {
            (Some(number), Ok(bound)) => number >= bound,
            _ => text.as_deref().is_some_and(|text| text >= value.as_str()),
        },
        Match::Max(value) => match (number, value.parse::<f64>()) {
            (Some(number), Ok(bound)) => number <= bound,
            _ => text.as_deref().is_some_and(|text| text <= value.as_str()),
        },
        Match::In(values) => {
            text.as_deref()
                .is_some_and(|text| values.iter().any(|value| value == text))
                || number.is_some_and(|number| {
                    values
                        .iter()
                        .any(|value| value.parse::<f64>() == Ok(number))
                })
        }
        Match::Null => text.is_none() && number.is_none(),
        Match::NotNull => text.is_some() || number.is_some(),
    }
}

/// The text value of one column, when it has one.
#[must_use]
pub fn field_text(
    record: &RequestRecord,
    column: norte_code_wire::request_query::Column,
) -> Option<String> {
    Some(match column {
        Column::Id => record.id.clone(),
        Column::Session => record.session.clone(),
        Column::NorteSession => record.norte_session.clone(),
        Column::Turn => record.turn.to_string(),
        Column::Provider => record.provider.clone(),
        Column::Model => record.model.clone(),
        Column::Endpoint => record.endpoint.clone()?,
        Column::StartedAt => record.started_at.to_rfc3339(),
        Column::DurationMs => record.duration_ms.to_string(),
        Column::FirstTokenMs => record.first_token_ms?.to_string(),
        Column::FirstTextMs => record.first_text_ms?.to_string(),
        Column::LastTokenMs => record.last_token_ms?.to_string(),
        Column::HttpStatus => record.http_status?.to_string(),
        Column::RetryCount => record.retry_count?.to_string(),
        Column::StreamChunkCount => record.stream_chunk_count?.to_string(),
        Column::MaxInterChunkGapMs => record.max_inter_chunk_gap_ms?.to_string(),
        Column::ResolvedModel => record.resolved_model.clone()?,
        Column::InputTokens => record.input_tokens?.to_string(),
        Column::OutputTokens => record.output_tokens?.to_string(),
        Column::ReasoningTokens => record.reasoning_tokens?.to_string(),
        Column::CacheReadTokens => record.cache_read_tokens?.to_string(),
        Column::CacheWriteTokens => record.cache_write_tokens?.to_string(),
        Column::EstimatedInputTokens => record.estimated_input_tokens?.to_string(),
        Column::CacheHit => record.cache_hit.to_string(),
        Column::ToolCalls => record.tool_calls.join(","),
        Column::Reasoning => record.reasoning.clone()?,
        Column::Params => record.params.to_string(),
        Column::Extensions => record.extensions.to_string(),
        Column::Metadata => record.metadata.to_string(),
        Column::CostUsd => record.cost_usd?.to_string(),
        Column::FinishReason => record.finish_reason.as_ref()?.to_string(),
        Column::Status => record.status.to_string(),
        Column::Error => record.error.clone()?,
        Column::ErrorKind => record.error_kind.as_ref()?.to_string(),
        Column::RetryAfterMs => record.retry_after_ms?.to_string(),
        Column::Sandbox => record.sandbox.to_string(),
        Column::SandboxNetwork => record.sandbox_network.to_string(),
    })
}

/// The numeric value of one column, when it is a number.
#[allow(clippy::cast_precision_loss)]
#[must_use]
pub fn field_number(
    record: &RequestRecord,
    column: norte_code_wire::request_query::Column,
) -> Option<f64> {
    match column {
        Column::Turn => Some(record.turn as f64),
        Column::DurationMs => Some(record.duration_ms as f64),
        Column::FirstTokenMs => record.first_token_ms.map(|value| value as f64),
        Column::FirstTextMs => record.first_text_ms.map(|value| value as f64),
        Column::LastTokenMs => record.last_token_ms.map(|value| value as f64),
        Column::HttpStatus => record.http_status.map(f64::from),
        Column::RetryCount => record.retry_count.map(f64::from),
        Column::StreamChunkCount => record.stream_chunk_count.map(|value| value as f64),
        Column::MaxInterChunkGapMs => record.max_inter_chunk_gap_ms.map(|value| value as f64),
        Column::InputTokens => record.input_tokens.map(|value| value as f64),
        Column::OutputTokens => record.output_tokens.map(|value| value as f64),
        Column::ReasoningTokens => record.reasoning_tokens.map(|value| value as f64),
        Column::CacheReadTokens => record.cache_read_tokens.map(|value| value as f64),
        Column::CacheWriteTokens => record.cache_write_tokens.map(|value| value as f64),
        Column::EstimatedInputTokens => record.estimated_input_tokens.map(|value| value as f64),
        Column::CacheHit => Some(f64::from(u8::from(record.cache_hit))),
        Column::CostUsd => record.cost_usd,
        Column::RetryAfterMs => record.retry_after_ms.map(|value| value as f64),
        Column::Sandbox => Some(f64::from(u8::from(record.sandbox))),
        Column::SandboxNetwork => Some(f64::from(u8::from(record.sandbox_network))),
        _ => None,
    }
}

/// Orders two records by one rule.
#[must_use]
pub fn compare(
    left: &RequestRecord,
    right: &RequestRecord,
    rule: &norte_code_wire::request_query::Order,
) -> std::cmp::Ordering {
    let order = match (
        field_number(left, rule.column),
        field_number(right, rule.column),
    ) {
        (Some(left), Some(right)) => left
            .partial_cmp(&right)
            .unwrap_or(std::cmp::Ordering::Equal),
        _ => match (
            field_text(left, rule.column),
            field_text(right, rule.column),
        ) {
            (Some(left), Some(right)) => left.cmp(&right),
            (Some(_), None) => std::cmp::Ordering::Greater,
            (None, Some(_)) => std::cmp::Ordering::Less,
            (None, None) => std::cmp::Ordering::Equal,
        },
    };
    if rule.descending {
        order.reverse()
    } else {
        order
    }
}

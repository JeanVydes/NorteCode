//! Filtering, ordering and paging a request ledger in memory.
//!
//! A backend that cannot push a query down to its own storage uses this to
//! answer it the same way, so the result does not depend on the backend.

use crate::request_record::RequestRecord;

/// Whether a record passes one filter.
#[must_use]
pub fn keeps(record: &RequestRecord, filter: &norte_code_wire::request_query::Filter) -> bool {
    use norte_code_wire::request_query::Match;
    let text = field_text(record, &filter.column);
    let number = field_number(record, &filter.column);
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
pub fn field_text(record: &RequestRecord, column: &str) -> Option<String> {
    Some(match column {
        "id" => record.id.clone(),
        "session" => record.session.clone(),
        "norte_session" => record.norte_session.clone(),
        "turn" => record.turn.to_string(),
        "provider" => record.provider.clone(),
        "model" => record.model.clone(),
        "endpoint" => record.endpoint.clone()?,
        "started_at" => record.started_at.to_rfc3339(),
        "duration_ms" => record.duration_ms.to_string(),
        "first_token_ms" => record.first_token_ms?.to_string(),
        "first_text_ms" => record.first_text_ms?.to_string(),
        "last_token_ms" => record.last_token_ms?.to_string(),
        "http_status" => record.http_status?.to_string(),
        "retry_count" => record.retry_count?.to_string(),
        "stream_chunk_count" => record.stream_chunk_count?.to_string(),
        "max_inter_chunk_gap_ms" => record.max_inter_chunk_gap_ms?.to_string(),
        "resolved_model" => record.resolved_model.clone()?,
        "input_tokens" => record.input_tokens?.to_string(),
        "output_tokens" => record.output_tokens?.to_string(),
        "reasoning_tokens" => record.reasoning_tokens?.to_string(),
        "cache_read_tokens" => record.cache_read_tokens?.to_string(),
        "cache_write_tokens" => record.cache_write_tokens?.to_string(),
        "estimated_input_tokens" => record.estimated_input_tokens?.to_string(),
        "cache_hit" => record.cache_hit.to_string(),
        "tool_calls" => record.tool_calls.join(","),
        "reasoning" => record.reasoning.clone()?,
        "params" => record.params.to_string(),
        "extensions" => record.extensions.to_string(),
        "metadata" => record.metadata.to_string(),
        "cost_usd" => record.cost_usd?.to_string(),
        "finish_reason" => record.finish_reason.clone()?,
        "status" => record.status.to_string(),
        "error" => record.error.clone()?,
        "error_kind" => record.error_kind.clone()?,
        "retry_after_ms" => record.retry_after_ms?.to_string(),
        "sandbox" => record.sandbox.to_string(),
        "sandbox_network" => record.sandbox_network.to_string(),
        _ => return None,
    })
}

/// The numeric value of one column, when it is a number.
#[allow(clippy::cast_precision_loss)]
#[must_use]
pub fn field_number(record: &RequestRecord, column: &str) -> Option<f64> {
    match column {
        "turn" => Some(record.turn as f64),
        "duration_ms" => Some(record.duration_ms as f64),
        "first_token_ms" => record.first_token_ms.map(|value| value as f64),
        "first_text_ms" => record.first_text_ms.map(|value| value as f64),
        "last_token_ms" => record.last_token_ms.map(|value| value as f64),
        "http_status" => record.http_status.map(f64::from),
        "retry_count" => record.retry_count.map(f64::from),
        "stream_chunk_count" => record.stream_chunk_count.map(|value| value as f64),
        "max_inter_chunk_gap_ms" => record.max_inter_chunk_gap_ms.map(|value| value as f64),
        "input_tokens" => record.input_tokens.map(|value| value as f64),
        "output_tokens" => record.output_tokens.map(|value| value as f64),
        "reasoning_tokens" => record.reasoning_tokens.map(|value| value as f64),
        "cache_read_tokens" => record.cache_read_tokens.map(|value| value as f64),
        "cache_write_tokens" => record.cache_write_tokens.map(|value| value as f64),
        "estimated_input_tokens" => record.estimated_input_tokens.map(|value| value as f64),
        "cache_hit" => Some(f64::from(u8::from(record.cache_hit))),
        "cost_usd" => record.cost_usd,
        "retry_after_ms" => record.retry_after_ms.map(|value| value as f64),
        "sandbox" => Some(f64::from(u8::from(record.sandbox))),
        "sandbox_network" => Some(f64::from(u8::from(record.sandbox_network))),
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
        field_number(left, &rule.column),
        field_number(right, &rule.column),
    ) {
        (Some(left), Some(right)) => left
            .partial_cmp(&right)
            .unwrap_or(std::cmp::Ordering::Equal),
        _ => match (
            field_text(left, &rule.column),
            field_text(right, &rule.column),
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

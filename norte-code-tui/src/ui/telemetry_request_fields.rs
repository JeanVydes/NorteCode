//! Supporting geometry and formatting for the parent view.
use super::Field;
pub(super) fn request_fields(record: &norte_code_wire::RequestSummary) -> Vec<Field> {
    let stream = record.chunks.map_or_else(
        || "not measured".to_owned(),
        |chunks| {
            let gap = record.max_gap_ms.map_or_else(
                || "gap not measured".to_owned(),
                |ms| format!("max gap {ms} ms"),
            );
            format!("{chunks} chunks · {gap}")
        },
    );
    vec![
        Field::new("id", terminalui::clip(&record.id, 34)),
        Field::new("model", terminalui::clip(&record.model, 34)),
        Field::new(
            "served model",
            record.resolved_model.as_deref().map_or_else(
                || "same or not reported".to_owned(),
                |model| terminalui::clip(model, 34),
            ),
        ),
        Field::new("provider", terminalui::clip(&record.provider, 34)),
        Field::new("status", record.status.as_str()),
        Field::new("started", record.started_at.clone()),
        Field::new("duration", format!("{} ms", record.duration_ms)),
        Field::new(
            "first output",
            record
                .first_token_ms
                .map_or_else(|| "not measured".to_owned(), |ms| format!("{ms} ms")),
        ),
        Field::new(
            "first text",
            record
                .first_text_ms
                .map_or_else(|| "not measured".to_owned(), |ms| format!("{ms} ms")),
        ),
        Field::new("stream", stream),
        Field::new(
            "tokens",
            format!(
                "{} in / {} out",
                record.input_tokens.unwrap_or(0),
                record.output_tokens.unwrap_or(0)
            ),
        ),
        Field::new(
            "cache",
            format!("{} read", record.cache_read_tokens.unwrap_or(0)),
        ),
        Field::new(
            "cost",
            record
                .cost_usd
                .map_or_else(|| "not reported".to_owned(), |cost| format!("${cost:.4}")),
        ),
        Field::new("tools", record.tool_calls.len().to_string()),
    ]
}

pub(super) fn short_session_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

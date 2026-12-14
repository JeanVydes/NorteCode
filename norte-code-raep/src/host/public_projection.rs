//! The common live stream and replay are observable. They carry tool identity
//! and status, not the argument channel or pre-edit source. The actual model
//! graph and separately authorized, short-lived approval prompt are untouched.
use super::HostError;
use norte_code_wire::payload::{TokenChannel, TokenDelta, ToolStarted};
use norte_code_wire::{
    CanonicalEvent, CanonicalEventPayload, CanonicalHistoryMessage, CanonicalTokenDelta,
    CanonicalToolCallStarted, Delta, HistoryContentPayload, HistoryItemKind, HistoryItemPayload,
    ReplayedKind, ServerEventKind,
};
use raep_types::{Envelope, FrameType, StandardFrameType};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

pub(super) fn event(kind: &mut ServerEventKind) {
    match kind {
        ServerEventKind::Delta(d) => clear_delta(&mut d.delta),
        ServerEventKind::ToolStarted(started) => {
            started.arguments = None;
            started.source = None;
        }
        _ => {}
    }
}
fn clear_delta(delta: &mut Delta) {
    if let Delta::ToolArguments { arguments, .. } = delta {
        arguments.clear();
    }
}

// Project the old envelope at the read boundary too: deleting or re-numbering
// an old record would break a client's resume cursor. Reject malformed sensitive
// payloads instead of forwarding their uninterpreted bytes.
fn rewrite<T: DeserializeOwned + Serialize>(
    body: &mut Value,
    mutate: impl FnOnce(&mut T),
) -> Result<(), HostError> {
    let mut value: T = serde_json::from_value(body.take()).map_err(|_| {
        HostError::InvalidFrame("invalid retained event; refresh the session".into())
    })?;
    mutate(&mut value);
    *body = serde_json::to_value(value)?;
    Ok(())
}
fn history_rows(rows: &mut Value) -> Result<(), HostError> {
    let Some(items) = rows.as_array_mut() else {
        return Err(HostError::InvalidFrame(
            "invalid retained history window".into(),
        ));
    };
    for raw in items {
        let row = HistoryItemPayload::deserialize(&*raw)
            .map_err(|_| HostError::InvalidFrame("invalid retained history item".into()))?;
        if row.kind == Some(HistoryItemKind::ToolCall)
            || (row.kind.is_none() && row.call_id.is_some())
        {
            *raw = serde_json::to_value(HistoryItemPayload {
                content: HistoryContentPayload::Text("tool call".into()),
                origin: None,
                ..row
            })?;
        }
    }
    Ok(())
}
pub(super) fn legacy(frame: &mut Envelope<Value>) -> Result<(), HostError> {
    let payload = &mut frame.payload;
    if let FrameType::Extension(tag) = &frame.kind {
        if !tag.starts_with("norte_code.") {
            return Ok(());
        }
        // Known old canonical envelopes used a flat tagged payload; match the
        // typed discriminator rather than modifying arbitrary extension JSON.
        let discriminator = CanonicalEvent::deserialize(&*payload).ok();
        let expected = match tag.as_str() {
            "norte_code.tool_started" | "norte_code.tool_call_started" => {
                Some(CanonicalEvent::ToolCallStarted)
            }
            "norte_code.delta" | "norte_code.token_delta" => Some(CanonicalEvent::TokenDelta),
            "norte_code.message_replayed" | "norte_code.history_message" => {
                Some(CanonicalEvent::HistoryMessage)
            }
            _ => None,
        };
        if expected.is_some() && expected != discriminator {
            return Err(HostError::InvalidFrame(
                "invalid retained event discriminator".into(),
            ));
        }
        match discriminator {
            Some(CanonicalEvent::ToolCallStarted) => {
                rewrite::<CanonicalEventPayload<CanonicalToolCallStarted>>(payload, |v| {
                    v.payload.arguments = None;
                    v.payload.source = None;
                })?;
            }
            Some(CanonicalEvent::TokenDelta) => {
                rewrite::<CanonicalEventPayload<CanonicalTokenDelta>>(payload, |v| {
                    clear_delta(&mut v.payload.delta);
                })?;
            }
            Some(CanonicalEvent::HistoryMessage) => {
                rewrite::<CanonicalEventPayload<CanonicalHistoryMessage>>(payload, |v| {
                    if v.payload.kind == ReplayedKind::ToolCall {
                        v.payload.text = "tool call".into();
                    }
                })?;
            }
            _ => {}
        }
        return Ok(());
    }
    match &frame.kind {
        FrameType::Standard(StandardFrameType::ToolCallStarted) => {
            rewrite::<ToolStarted>(payload, |v| {
                v.arguments = Value::Null;
                v.source = None;
            })
        }
        FrameType::Standard(StandardFrameType::TokenDelta) => rewrite::<TokenDelta>(payload, |v| {
            if v.channel == TokenChannel::ToolArguments {
                v.delta.clear();
            }
        }),
        FrameType::Standard(StandardFrameType::HistoryPage) => {
            payload.get_mut("items").map_or(Ok(()), history_rows)
        }
        FrameType::Standard(StandardFrameType::SessionState) => payload
            .get_mut("history_summary")
            .map_or(Ok(()), history_rows),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn retained_history_preserves_rows_and_cursor_not_private_tool_details() {
        let mut frame = Envelope::new(
            FrameType::Standard(StandardFrameType::HistoryPage),
            json!({
                "items":[{"id":"a","kind":"tool_call","call_id":"c","content":"private-fixture"},
                         {"id":"b","call_id":"c","content":{"role":"assistant","content":"private-fixture"}},
                         {"id":"d","kind":"tool_result","content":"visible result"}],
                "next":"8", "has_more": true
            }),
            1,
        );
        let frame_id = frame.id.clone();
        legacy(&mut frame).expect("project");
        assert_eq!(frame.id, frame_id);
        assert_eq!(frame.payload["next"], "8");
        assert_eq!(frame.payload["items"][0]["call_id"], "c");
        assert_eq!(frame.payload["items"][2]["content"], "visible result");
        assert!(!frame.payload.to_string().contains("private-fixture"));
    }
    #[test]
    fn retained_tool_start_is_metadata_only_and_unknown_sensitive_shape_is_not_forwarded() {
        let mut frame = Envelope::new(
            FrameType::Standard(StandardFrameType::ToolCallStarted),
            json!({
                "tool_call_id":"id","tool_name":"read","source":"private-fixture","arguments":{"path":"private-fixture"}
            }),
            1,
        );
        legacy(&mut frame).expect("project");
        assert_eq!(frame.payload["tool_name"], "read");
        assert!(!frame.payload.to_string().contains("private-fixture"));
        let mut malformed = Envelope::new(
            FrameType::Extension("norte_code.tool_started".into()),
            json!({"note":"private-fixture"}),
            1,
        );
        assert!(legacy(&mut malformed).is_err());
    }
}

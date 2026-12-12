//! Small conversions the turn loop shares.

use norte::Role;
use norte::domain::message::Message;
use norte::domain::part::Part;

use norte_code_wire::MessageRole;

/// One replayed part: what it is, its text, and the call it belongs to.
pub(super) type ReplayedPart = (norte_code_wire::ReplayedKind, String, Option<String>);

/// The text of a message for the replay: each text, reasoning, tool call and
/// tool result part on its own line, so a tool turn still reads.
pub(crate) fn replay_text(message: &Message) -> Vec<ReplayedPart> {
    use norte_code_wire::ReplayedKind;
    let mut out: Vec<ReplayedPart> = Vec::new();
    for part in &message.parts {
        match part {
            Part::Text(text) if !text.text.trim().is_empty() => {
                out.push((ReplayedKind::Text, text.text.clone(), None));
            }
            Part::Reasoning(reasoning) if !reasoning.text.trim().is_empty() => {
                out.push((ReplayedKind::Reasoning, reasoning.text.clone(), None));
            }
            Part::Refusal(refusal) if !refusal.text.trim().is_empty() => {
                out.push((ReplayedKind::Refusal, refusal.text.clone(), None));
            }
            Part::ToolCall(call) => {
                out.push((
                    ReplayedKind::ToolCall,
                    call.name.to_string(),
                    Some(call.call_id.to_string()),
                ));
            }
            Part::ToolResult(result) => {
                let text = result
                    .parts
                    .iter()
                    .filter_map(Part::as_text)
                    .collect::<Vec<_>>()
                    .join("\n");
                let text = if text.is_empty() {
                    result
                        .structured
                        .as_ref()
                        .and_then(|value| serde_json::to_string_pretty(value).ok())
                        .unwrap_or_else(|| "(tool result)".to_owned())
                } else {
                    text
                };
                out.push((
                    ReplayedKind::ToolResult,
                    text,
                    Some(result.call_id.to_string()),
                ));
            }
            _ => {}
        }
    }
    out
}

/// Whether a tool's own result says it was let go of.
///
/// The shell renders `code: detached` into the structured value it returns, so
/// a host holding both the structured result and the event can tell a call that
/// stopped waiting from one that failed.
pub(crate) fn is_detached(output: &norte::ToolOutput) -> bool {
    output
        .structured
        .as_ref()
        .and_then(|value| value.get("code"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|code| code == "detached")
}

/// A result for the model, clipped to a readable head with a note that the
/// rest is available elsewhere.
///
/// Returns the clipped text and whether anything was left out. The two
/// reports that tell the model a background job ended used to clip at the
/// same number and word the omission differently.
pub(crate) fn clip_report(text: &str, limit: usize) -> (String, bool) {
    let clipped: String = text.chars().take(limit).collect();
    let truncated = text.chars().count() > limit;
    (clipped, truncated)
}

/// The wire name of a message's role.
pub(crate) fn role_name(role: Role) -> MessageRole {
    match role {
        Role::System => MessageRole::System,
        Role::Developer => MessageRole::Developer,
        Role::User => MessageRole::User,
        Role::Assistant => MessageRole::Assistant,
        Role::Tool => MessageRole::Tool,
        _ => MessageRole::Unknown,
    }
}

use crate::runtime::EngineEvent;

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
pub(super) fn session_phase(phase: norte_code_wire::TurnPhaseName) -> norte_code_wire::Phase {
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

/// Older archive rows may contain a formatted tool name and private input.
pub(super) fn archived_text(kind: norte_code_wire::ReplayedKind, text: String) -> String {
    if kind == norte_code_wire::ReplayedKind::ToolCall {
        "tool call".into()
    } else {
        text
    }
}

//! Parse configuration input once at the boundary.
use super::{ProtocolReasoning, ReasoningEffort, ReasoningError, effort_name};
use serde_json::Value;

/// Parses `reasoning.default` from the config.
///
/// # Errors
///
/// Returns [`ReasoningError`] when the value is not a shape a setting can take.
pub fn parse_configured_reasoning(value: &Value) -> Result<ProtocolReasoning, ReasoningError> {
    match value {
        Value::Null => Ok(ProtocolReasoning::Automatic),
        Value::String(text) => parse_reasoning_name(text),
        Value::Number(number) => {
            let tokens = number
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .filter(|value| *value > 0)
                .ok_or(ReasoningError::Budget)?;
            Ok(ProtocolReasoning::Budget { tokens })
        }
        Value::Object(map) => {
            if let Some(Value::String(kind)) = map.get("reasoning") {
                match kind.as_str() {
                    "automatic" | "auto" => return Ok(ProtocolReasoning::Automatic),
                    "disabled" | "off" => return Ok(ProtocolReasoning::Disabled),
                    "effort" => {
                        let effort = map
                            .get("effort")
                            .and_then(Value::as_str)
                            .ok_or(ReasoningError::Effort)?;
                        return parse_reasoning_name(effort);
                    }
                    "budget" => {
                        let tokens = map
                            .get("tokens")
                            .and_then(Value::as_u64)
                            .and_then(|value| u32::try_from(value).ok())
                            .filter(|value| *value > 0)
                            .ok_or(ReasoningError::Budget)?;
                        return Ok(ProtocolReasoning::Budget { tokens });
                    }
                    other => {
                        return Err(ReasoningError::Unknown(other.to_string()));
                    }
                }
            }
            if let Some(tokens) = map.get("budget").or_else(|| map.get("tokens")) {
                let tokens = tokens
                    .as_u64()
                    .and_then(|value| u32::try_from(value).ok())
                    .filter(|value| *value > 0)
                    .ok_or(ReasoningError::Budget)?;
                return Ok(ProtocolReasoning::Budget { tokens });
            }
            if let Some(effort) = map.get("effort").and_then(Value::as_str) {
                return parse_reasoning_name(effort);
            }
            Err(ReasoningError::Shape)
        }
        _ => Err(ReasoningError::Value),
    }
}

/// Parses `auto`, `off` or one of Norte's effort names.
fn parse_reasoning_name(text: &str) -> Result<ProtocolReasoning, ReasoningError> {
    let normalized = text.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "auto" | "automatic" => Ok(ProtocolReasoning::Automatic),
        "off" | "none" | "disabled" => Ok(ProtocolReasoning::Disabled),
        _ => parse_reasoning_effort(text)
            .map(|effort| ProtocolReasoning::Effort {
                effort: effort_name(effort).to_owned(),
            })
            .ok_or_else(|| ReasoningError::Unknown(text.to_owned())),
    }
}

/// Maps an effort name to Norte's enum.
pub(super) fn parse_reasoning_effort(name: &str) -> Option<ReasoningEffort> {
    match name.trim().to_ascii_lowercase().as_str() {
        "minimal" => Some(ReasoningEffort::Minimal),
        "low" => Some(ReasoningEffort::Low),
        "medium" => Some(ReasoningEffort::Medium),
        "high" => Some(ReasoningEffort::High),
        "xhigh" => Some(ReasoningEffort::XHigh),
        "max" => Some(ReasoningEffort::Max),
        _ => None,
    }
}

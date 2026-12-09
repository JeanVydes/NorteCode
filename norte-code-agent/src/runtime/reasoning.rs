//! Reasoning settings: parsing, validation and resolution against a model.
//!
//! A setting arrives from a client, a config file or a session override, and it
//! means nothing until it is checked against what the model declares it can do.
//! That check lives here, away from any service: it is a pure decision over a
//! setting and a capability, and every caller (a turn, a compaction, a title)
//! reaches the same answer through the same code.

use norte::{Reasoning as ReasoningCapability, ReasoningEffort, ReasoningRequest};
use norte_code_wire::Reasoning as ProtocolReasoning;
use serde_json::Value;

/// A reasoning setting that cannot be read or applied.
#[derive(Debug, thiserror::Error)]
pub enum ReasoningError {
    /// A budget is not a positive integer.
    #[error("a reasoning budget must be a positive integer")]
    Budget,
    /// An effort object carries no effort.
    #[error("`reasoning.effort` must be a string")]
    Effort,
    /// The settings object names no recognised form.
    #[error("expected `auto`, `off`, an effort object or a budget object")]
    Shape,
    /// The value is not a string, number or object.
    #[error("expected a string, a number or an object")]
    Value,
    /// The setting names something this build does not know.
    #[error("unknown reasoning setting `{0}`; use `auto`, `off` an effort or a budget")]
    Unknown(String),
    /// The model does not allow turning reasoning off.
    #[error("the model does not allow turning reasoning off")]
    CannotDisable,
    /// The model has no reasoning at all.
    #[error("the model does not support reasoning; omit the setting or use `auto`")]
    Unsupported,
    /// The effort is not one this build knows.
    #[error("unknown effort `{effort}`; the model supports {supported}")]
    UnknownEffort {
        /// The effort that was asked for.
        effort: String,
        /// The efforts the model supports.
        supported: String,
    },
    /// The model does not accept a token budget.
    #[error("the model does not accept a reasoning token budget")]
    UnsupportedBudget,
    /// A budget of zero cannot be applied.
    #[error("the reasoning budget must be at least one token")]
    EmptyBudget,
    /// The budget is above the model's ceiling.
    #[error("the model accepts at most {max} reasoning tokens")]
    BudgetTooLarge {
        /// The ceiling.
        max: u32,
    },
    /// The model does not offer that effort.
    #[error("the model does not support effort `{effort}`; it supports {supported}")]
    UnavailableEffort {
        /// The effort that was asked for.
        effort: &'static str,
        /// The efforts the model supports.
        supported: String,
    },
}

impl ReasoningError {
    /// The error a service reports, which is this one wrapped as its own.
    fn into_service_error(self) -> crate::ServiceError {
        crate::ServiceError::Reasoning(self)
    }
}

/// Resolves the effective reasoning setting without turning it into a Norte
/// request.
///
/// An explicit setting wins over the configured default. Every setting is
/// checked before the turn starts: an unsupported effort or budget is a typed
/// error, never a silent downgrade. This is also what debug output shows: an
/// implicit `auto` becomes medium (or the closest lower declared effort) when
/// the model supports reasoning.
///
/// # Errors
///
/// Returns [`crate::ServiceError::Reasoning`] when the setting is malformed,
/// the model does not support it, or a budget exceeds the model's cap.
pub fn effective_reasoning(
    requested: Option<&ProtocolReasoning>,
    configured: &Value,
    capabilities: &ReasoningCapability,
) -> Result<ProtocolReasoning, crate::ServiceError> {
    let setting = if let Some(setting) = requested {
        setting.clone()
    } else {
        let configured = parse_configured_reasoning(configured)?;
        // The implicit default is medium: it leaves room for a useful answer
        // without asking every model for its most expensive effort. When a
        // model does not declare medium, prefer the closest effort below it
        // rather than jumping to high. Models with no declared efforts keep
        // `auto`, which is the only safe request.
        if matches!(configured, ProtocolReasoning::Automatic) {
            implicit_effort(capabilities).map_or(configured, |effort| ProtocolReasoning::Effort {
                effort: effort_name(effort).to_owned(),
            })
        } else {
            configured
        }
    };
    validate_reasoning(&setting, capabilities)?;
    Ok(setting)
}

/// Resolves the effective setting and maps it to the engine's request type.
///
/// # Errors
///
/// Returns [`crate::ServiceError::Reasoning`] for any setting the model cannot
/// take, exactly like [`effective_reasoning`].
pub fn resolve_reasoning(
    requested: Option<&ProtocolReasoning>,
    configured: &Value,
    capabilities: &ReasoningCapability,
) -> Result<ReasoningRequest, crate::ServiceError> {
    let setting = effective_reasoning(requested, configured, capabilities)?;
    validate_reasoning(&setting, capabilities)
}

/// The effort an implicit `auto` resolves to.
///
/// Medium is the default. When the model does not declare it, the closest
/// lower effort avoids the top end; high is used only when it is the sole
/// declared effort.
fn implicit_effort(capabilities: &ReasoningCapability) -> Option<ReasoningEffort> {
    if !capabilities.supported {
        return None;
    }
    [
        ReasoningEffort::Medium,
        ReasoningEffort::Low,
        ReasoningEffort::Minimal,
        ReasoningEffort::High,
    ]
    .into_iter()
    .find(|effort| capabilities.efforts.contains(effort))
}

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
fn parse_reasoning_effort(name: &str) -> Option<ReasoningEffort> {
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

/// Checks one setting against the model's declared reasoning capabilities.
fn validate_reasoning(
    setting: &ProtocolReasoning,
    capabilities: &ReasoningCapability,
) -> Result<ReasoningRequest, crate::ServiceError> {
    match setting {
        ProtocolReasoning::Automatic => Ok(ReasoningRequest::Automatic),
        ProtocolReasoning::Disabled => {
            if capabilities.supported && !capabilities.can_disable {
                return Err(ReasoningError::CannotDisable.into_service_error());
            }
            Ok(ReasoningRequest::Disabled)
        }
        ProtocolReasoning::Effort { effort } => {
            if !capabilities.supported {
                return Err(ReasoningError::Unsupported.into_service_error());
            }
            let Some(effort) = parse_reasoning_effort(effort) else {
                return Err(ReasoningError::UnknownEffort {
                    effort: effort.clone(),
                    supported: effort_choices(capabilities),
                }
                .into_service_error());
            };
            if !capabilities.efforts.contains(&effort) {
                return Err(ReasoningError::UnavailableEffort {
                    effort: effort_name(effort),
                    supported: effort_choices(capabilities),
                }
                .into_service_error());
            }
            Ok(ReasoningRequest::Effort(effort))
        }
        ProtocolReasoning::Budget { tokens } => {
            if !capabilities.supported || !capabilities.supports_budget {
                return Err(ReasoningError::UnsupportedBudget.into_service_error());
            }
            if *tokens == 0 {
                return Err(ReasoningError::EmptyBudget.into_service_error());
            }
            if let Some(max) = capabilities.max_budget
                && *tokens > max
            {
                return Err(ReasoningError::BudgetTooLarge { max }.into_service_error());
            }
            Ok(ReasoningRequest::Budget(*tokens))
        }
    }
}

/// The effort names a model accepts, for an error message.
fn effort_choices(capabilities: &ReasoningCapability) -> String {
    if capabilities.efforts.is_empty() {
        return "no explicit efforts (use `auto`)".to_owned();
    }
    capabilities
        .efforts
        .iter()
        .map(|effort| format!("`{}`", effort_name(*effort)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The host's spelling of an effort.
#[must_use]
pub fn effort_name(effort: ReasoningEffort) -> &'static str {
    match effort {
        ReasoningEffort::Minimal => "minimal",
        ReasoningEffort::Low => "low",
        ReasoningEffort::Medium => "medium",
        ReasoningEffort::High => "high",
        ReasoningEffort::XHigh => "xhigh",
        ReasoningEffort::Max => "max",
        // A future level has no host spelling until this crate learns it.
        _ => "other",
    }
}

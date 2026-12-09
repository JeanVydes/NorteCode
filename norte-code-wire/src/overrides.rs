//! The `agent_override` fragment a client sends and a host decodes (RFC 6/7).

use serde::{Deserialize, Serialize};

/// A request to configure a session or a turn.
///
/// One type for both ends: the client builds it and the host reads it, so a
/// field cannot be spelled one way going out and another coming in. Unknown
/// keys are refused, which is the host's closed set: a field it cannot honour
/// is an error naming it, never a silent no-op.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentOverride {
    /// Additional user instructions for a newly created session, never a profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ephemeral_agent: Option<EphemeralAgent>,
    /// The reasoning ask.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningOverride>,
    /// The model to switch to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelOverride>,
    /// The provider to switch to, keeping the model when one was named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

/// What a client asks of the model's reasoning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningMode {
    /// No reasoning.
    #[serde(alias = "disabled")]
    Off,
    /// The model decides.
    #[serde(alias = "automatic")]
    Auto,
    /// Reasoning on, with an effort or a budget.
    On,
}

/// The `reasoning` fragment: a mode and, for `on`, an effort or a budget.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReasoningOverride {
    /// What is asked of the reasoning; absent reads as [`ReasoningMode::Auto`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ReasoningMode>,
    /// The effort name, for `mode: on`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The token budget, for `mode: on`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_tokens: Option<u32>,
}

/// The `model` fragment: which model, served by which provider.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelOverride {
    /// The model id the catalogue knows.
    pub id: String,
    /// The provider that serves it, when it is not named beside the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

/// A transient persona; no policy, provider, or identity fields are accepted.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EphemeralAgent {
    #[serde(deserialize_with = "read_instructions")]
    instructions: String,
}

fn read_instructions<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<String, D::Error> {
    let value = String::deserialize(decoder)?;
    if value.trim().is_empty() || value.len() > 16 * 1024 {
        return Err(serde::de::Error::custom(
            "instructions must be nonblank and at most 16 KiB",
        ));
    }
    Ok(value)
}

impl EphemeralAgent {
    /// Additional user-level context included with requests for this session.
    #[must_use]
    pub fn instructions(&self) -> &str {
        &self.instructions
    }
}

impl std::fmt::Debug for EphemeralAgent {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.write_str("EphemeralAgent { instructions: <redacted> }")
    }
}

#[cfg(test)]
mod persona_tests {
    use super::EphemeralAgent;
    #[test]
    fn persona_is_bounded_closed_and_redacted() {
        let parse = |value| serde_json::from_value::<EphemeralAgent>(value);
        let valid = parse(serde_json::json!({"instructions":"marker"})).unwrap();
        assert!(!format!("{valid:?}").contains("marker"));
        for invalid in [
            serde_json::json!({"instructions":" "}),
            serde_json::json!({"instructions":"x".repeat(16385)}),
            serde_json::json!({"instructions":"marker","tools":[]}),
        ] {
            assert!(parse(invalid).is_err());
        }
    }
}

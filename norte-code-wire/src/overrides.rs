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

/// A typed request to bind a non-global agent to a new session. The caller
/// supplies its canonical configuration types, keeping the I/O-free wire crate
/// independent of the config loader and secret store.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefinedSessionRequest<S> {
    /// Registered authority profile, required for a patch; absent selects the host default for a full definition.
    pub agent_id: Option<String>,
    /// Full definition or explicit patch, as described by the shared config schema.
    pub agent_selection: S,
    /// Title of the new session, if any.
    pub title: Option<String>,
    /// Highest-precedence provider override, resolved by the host.
    pub provider: Option<String>,
    /// Highest-precedence model override, resolved by the host.
    pub model: Option<String>,
}

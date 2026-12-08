//! RAEP request payloads accepted by the host.

use serde_json::Value;
use std::collections::HashMap;

use super::HostError;

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImportCommitRequest {
    #[serde(default)]
    pub(super) agent_map: HashMap<String, String>,
    #[serde(default)]
    pub(super) carry_usage: Option<bool>,
    #[serde(default)]
    pub(super) decryption_jwk: Option<Value>,
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct PortableHistoryItem {
    pub(super) role: norte_code_wire::TextRole,
    pub(super) content: Value,
    #[serde(default)]
    pub(super) turn_id: Option<String>,
    #[serde(default)]
    pub(super) timestamp: Option<i64>,
    #[serde(default)]
    pub(super) origin: Option<Value>,
    #[serde(default)]
    pub(super) provenance: Option<Value>,
    #[serde(default)]
    pub(super) rewound: bool,
}

/// The `SESSION_CONFIGURED` payload.
#[derive(Debug, serde::Serialize)]
pub(crate) struct SessionConfiguredPayload {
    pub(super) applied: bool,
}

/// A `SESSION_CONFIGURE` payload as this host accepts it (RFC 8.1).
///
/// The payload is the standard one — `agent_id`, `agent_override`,
/// `options`, `apply` — not a serialised [`AgentCommand`]. The host
/// translates its known fields onto service requests; anything it cannot
/// express fails with `AGENT_OVERRIDE_DENIED` instead of being ignored.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
pub(crate) struct SessionConfigurePayload {
    /// Switch to another agent. Only honoured when it names the host's
    /// configured agent; anything else is `agent_mismatch`.
    #[serde(default)]
    pub(super) agent_id: Option<String>,
    /// Per-session configuration fragment. See [`decode_override`].
    #[serde(default)]
    pub(super) agent_override: Option<norte_code_wire::overrides::AgentOverride>,
    /// Session options supported by this host.
    #[serde(default)]
    pub(super) options: Option<Value>,
    /// When the change applies. This host supports immediate application only.
    #[serde(default)]
    pub(super) apply: Option<ConfigureApplyPolicy>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ConfigureApplyPolicy {
    Now,
    NextTurn,
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionOptions {
    #[serde(default)]
    job_turn_policy: Option<norte_code_wire::JobTurnPolicy>,
}

pub(crate) fn parse_job_turn_policy(
    options: Option<&Value>,
) -> Result<Option<norte_code_wire::JobTurnPolicy>, HostError> {
    let Some(options) = options else {
        return Ok(None);
    };
    let options: SessionOptions = serde_json::from_value(options.clone()).map_err(|error| {
        HostError::InvalidFrame(format!("SESSION_OPTIONS_UNSUPPORTED: {error}"))
    })?;
    Ok(options.job_turn_policy)
}

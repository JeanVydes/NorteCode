//! Decoding session and turn configuration overrides.

use serde_json::Value;

use super::HostError;

/// Extracts the reasoning, model and budget overrides from one override
/// object.
///
/// Only the fields in the closed set below are accepted; any other key
/// fails with `AGENT_OVERRIDE_DENIED`, so a client that sends a field this
/// host cannot honour gets an error naming it rather than a silent no-op.
pub(crate) type OverrideParts = (Option<norte_code_wire::Reasoning>, Option<(String, String)>);

pub(crate) fn decode_override(value: &Value) -> Result<OverrideParts, HostError> {
    let decoded: norte_code_wire::overrides::AgentOverride = serde_json::from_value(value.clone())
        .map_err(|error| HostError::InvalidFrame(format!("AGENT_OVERRIDE_DENIED: {error}")))?;
    let reasoning = decoded
        .reasoning
        .as_ref()
        .map(decode_reasoning_override)
        .transpose()?;
    let model = match (decoded.model, decoded.provider) {
        (Some(model), provider) => {
            Some((model.provider.or(provider).unwrap_or_default(), model.id))
        }
        (None, Some(provider)) => Some((provider, String::new())),
        (None, None) => None,
    };
    Ok((reasoning, model))
}

/// Rejects override values this host cannot honour.
///
/// This is the `AGENT_OVERRIDE_DENIED` check the spec requires (RFC 7):
/// narrowing is allowed, widening scopes, tool sets or budgets is not. This
/// host has no scopes or tool sets to widen, and budgets can only be set —
/// there is no raise — so the check is that the value decodes at all. A
/// malformed value fails here, naming the field, instead of deep inside the
/// service.
pub(crate) fn validate_override(
    reasoning: Option<&norte_code_wire::Reasoning>,
    model: Option<&(String, String)>,
) -> Result<(), HostError> {
    if let Some(norte_code_wire::Reasoning::Effort { effort }) = reasoning
        && effort.is_empty()
    {
        return Err(HostError::InvalidFrame(
            "reasoning.effort must not be empty".to_owned(),
        ));
    }
    if let Some((_, model_id)) = model
        && model_id.is_empty()
    {
        return Err(HostError::InvalidFrame(
            "model.id must not be empty".to_owned(),
        ));
    }
    Ok(())
}

/// Decodes a `reasoning` override object into a [`norte_code_wire::Reasoning`].
///
/// The wire shape follows the `AgentSpec` fragment (RFC 7): `mode`
/// (`off`/`auto`/`on`), `effort` (a name) and `budget_tokens`. `mode: on`
/// without an effort maps to `Effort` with the service's default effort;
/// `mode: auto` maps to `Automatic` and `mode: off` to `Disabled`.
pub(crate) fn decode_reasoning_override(
    value: &norte_code_wire::overrides::ReasoningOverride,
) -> Result<norte_code_wire::Reasoning, HostError> {
    let mode = value.mode.as_deref().unwrap_or("auto");
    Ok(match mode {
        "off" | "disabled" => norte_code_wire::Reasoning::Disabled,
        "auto" | "automatic" => norte_code_wire::Reasoning::Automatic,
        "on" => {
            if let Some(tokens) = value.budget_tokens {
                norte_code_wire::Reasoning::Budget { tokens }
            } else if let Some(effort) = &value.effort {
                norte_code_wire::Reasoning::Effort {
                    effort: effort.clone(),
                }
            } else {
                norte_code_wire::Reasoning::Effort {
                    effort: "medium".to_owned(),
                }
            }
        }
        other => {
            return Err(HostError::InvalidFrame(format!(
                "reasoning.mode `{other}` is not supported"
            )));
        }
    })
}

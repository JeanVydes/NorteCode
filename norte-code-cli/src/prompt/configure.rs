//! Apply explicit session model and reasoning choices.
use super::{Failure, FailureKind, Options, RestClient, SessionKey};
/// Applies the run's reasoning and model overrides to the session.
pub(super) async fn configure(
    api: &RestClient,
    session: &str,
    provider: Option<&str>,
    model: Option<&str>,
    options: &Options,
) -> Result<(), Failure> {
    let key = SessionKey::new(session.to_owned());
    if let Some((provider, model)) = model_pair(options, provider, model) {
        api.command(
            Some(session),
            norte_code_wire::ClientRequestKind::SetModel {
                session: key.clone(),
                provider,
                model,
            },
        )
        .await
        .map_err(|error| {
            Failure::new(
                FailureKind::ModelIncompatible,
                format!("the session did not take the model: {error}"),
            )
        })?;
    }
    if let Some(reasoning) = options.thinking.as_deref().map(thinking_value) {
        api.command(
            Some(session),
            norte_code_wire::ClientRequestKind::SetReasoning {
                session: key,
                scope: norte_code_wire::ReasoningScope::Session,
                reasoning,
            },
        )
        .await
        .map_err(|error| {
            Failure::new(
                FailureKind::ModelIncompatible,
                format!("the session did not take the reasoning: {error}"),
            )
        })?;
    }
    Ok(())
}

/// The provider and model a run asks for.
///
/// A model alone keeps the session's provider, so `--model` does not need
/// `--provider` beside it, and a provider alone switches only the provider.
fn model_pair(
    options: &Options,
    current_provider: Option<&str>,
    current_model: Option<&str>,
) -> Option<(String, String)> {
    // No request to switch: leave the session following its registered model policy.
    // Bound requests already applied explicit flags atomically before creation.
    if options.selection.is_some() || (options.provider.is_none() && options.model.is_none()) {
        return None;
    }
    let provider = options
        .provider
        .clone()
        .or_else(|| current_provider.map(str::to_owned));
    let model = options
        .model
        .clone()
        .or_else(|| current_model.map(str::to_owned));
    // One half without the other is a pair the service could not resolve, and
    // a change that names only a provider keeps the model it had.
    match (provider, model) {
        (Some(provider), Some(model)) => Some((provider, model)),
        _ => None,
    }
}

/// The wire form of a reasoning setting.
fn thinking_value(setting: &str) -> norte_code_wire::Reasoning {
    match setting {
        "auto" => norte_code_wire::Reasoning::Automatic,
        "off" => norte_code_wire::Reasoning::Disabled,
        other => match other.strip_prefix("budget:") {
            Some(tokens) => norte_code_wire::Reasoning::Budget {
                tokens: tokens.parse().unwrap_or(0),
            },
            None => norte_code_wire::Reasoning::Effort {
                effort: other.to_owned(),
            },
        },
    }
}

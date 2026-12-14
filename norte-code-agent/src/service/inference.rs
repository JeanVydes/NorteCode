//! Re-resolve host-owned execution state at each model-request boundary. No
//! mutation of durable transcript nodes or of a previously offered executor.
use super::{
    Service, ServiceError, compaction_mechanism::CompactionGate,
    configuration::RuntimeConfiguration, construction::SubmittedText,
};
use crate::{ModelSpec, runtime::Harness};
use norte::{
    Error, GenerationCapabilities, ParameterSupport, SupportedParam,
    id::{VendorExtensionKey, WireFamily},
    model::TurnOptions,
};
use norte_code_wire::{Reasoning, SessionKey};
use std::sync::Arc;
mod policy;

#[cfg(test)]
#[path = "../../tests/unit/service/inference.rs"]
mod tests;

#[derive(Debug, thiserror::Error)]
#[error("selected model cannot enforce the original route's output limit")]
struct OutputLimitUnavailable;

/// A model ceiling does not imply that the request can control output length.
/// An alternative must still respect the original route's ceiling, either by
/// construction or through an explicitly supported request parameter.
fn routed_output_limit(
    original: Option<u64>,
    selected: &GenerationCapabilities,
) -> Result<Option<u64>, OutputLimitUnavailable> {
    let ceiling = selected.max_output();
    match selected
        .generation()
        .support(SupportedParam::MaxOutputTokens)
    {
        ParameterSupport::Supported => Ok(match (original, ceiling) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }),
        ParameterSupport::Unknown | ParameterSupport::Unsupported => {
            if let Some(limit) = original
                && ceiling.is_none_or(|max| max > limit)
            {
                return Err(OutputLimitUnavailable);
            }
            Ok(None)
        }
    }
}

/// Parses profile-owned wire extension keys before the provider is called.
fn apply_wire_extensions(
    options: &mut TurnOptions,
    profile: &norte_code_config::Config,
) -> norte::Result<()> {
    for (key, value) in &profile.extensions {
        let (family, path) = key.split_once(':').ok_or_else(|| {
            Error::InvalidInput(
                "invalid vendor extension key; expected <wire-family>:<path>".to_owned(),
            )
        })?;
        options.extensions.insert(
            VendorExtensionKey::new(WireFamily::new(family.to_owned())?, path.to_owned())?,
            value.clone(),
        );
    }
    Ok(())
}

impl Service {
    pub(super) fn effective_spec_at(
        &self,
        key: &SessionKey,
        state: &RuntimeConfiguration,
    ) -> Result<Option<ModelSpec>, ServiceError> {
        let (recorded, follows) = self
            .sessions
            .read(key, |r| (r.durable.spec.clone(), r.durable.model_selection))
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        let profile = self.profile_for_session_in(key, state)?;
        if !state.routes_validated {
            // Embedding hosts may supply a ready-made model without a file catalogue.
            return Ok(recorded);
        }
        let pair = if follows == norte_code_core::session_stats::ModelSelection::Profile {
            match (&profile.default_provider, &profile.default_model) {
                (Some(p), Some(m)) => Some((p.as_str(), m.as_str())),
                (None, None) => return Ok(None),
                _ => return Err(ServiceError::NoModelConfigured),
            }
        } else {
            recorded
                .as_ref()
                .map(|s| (s.provider.as_str(), s.model.as_str()))
        };
        pair.map(|(p, m)| self.default_spec_for(&profile, &state.catalog(), p, m))
            .transpose()
    }

    pub(super) fn live_engine(
        self: &Arc<Self>,
        key: &SessionKey,
        gate: Option<Arc<CompactionGate>>,
        requested: Option<Reasoning>,
        submitted: Option<(u64, &ModelSpec)>,
    ) -> Result<Harness, ServiceError> {
        self.routed_engine(
            key,
            gate,
            requested,
            &std::collections::BTreeSet::new(),
            None,
            submitted,
        )?
        .ok_or_else(|| ServiceError::History("initial engine was not prepared".into()))
    }
    fn initial_spec(
        &self,
        key: &SessionKey,
        state: &RuntimeConfiguration,
        submitted: Option<(u64, &ModelSpec)>,
    ) -> Result<ModelSpec, ServiceError> {
        if let Some((revision, _)) = submitted
            && (revision != state.revision() || self.plugin_configuration.get().is_some())
        {
            return Err(ServiceError::TurnGateClosed);
        }
        let spec = self
            .effective_spec_at(key, state)?
            .ok_or_else(|| self.missing_model_error_for_session(key))?;
        if submitted.is_some_and(|(_, route)| !route.same_fixed_route(&spec)) {
            return Err(ServiceError::TurnGateClosed);
        }
        Ok(spec)
    }

    pub(super) fn routed_engine(
        self: &Arc<Self>,
        key: &SessionKey,
        gate: Option<Arc<CompactionGate>>,
        requested: Option<Reasoning>,
        attempted: &std::collections::BTreeSet<String>,
        previous: Option<&norte::ModelRef>,
        submitted: Option<(u64, &ModelSpec)>,
    ) -> Result<Option<Harness>, ServiceError> {
        let state = self.configuration.active();
        let mut spec = self.initial_spec(key, &state, submitted)?;
        let profile = self.profile_for_session_in(key, &state)?;
        self.check_fixed_ports(Some(key), &profile, gate.is_some())?;
        let original_cap = spec.capabilities.max_output();
        if let Some(host) = self.plugin_configuration.get()
            && state.routes_validated
        {
            if submitted.is_some() {
                return Err(ServiceError::TurnGateClosed);
            }
            let (alternatives, policies) =
                host.route_policies(&profile.id, &spec.provider, &profile.plugins);
            if let Some(selected) =
                policy::select_model(&spec.model, &alternatives, &policies, attempted)?
            {
                spec =
                    self.default_spec_for(&profile, &state.catalog(), &spec.provider, &selected)?;
            }
        }
        if previous
            .is_some_and(|r| r.provider.as_str() == spec.provider && r.model.as_str() == spec.model)
        {
            return Ok(None);
        }
        let mut options = TurnOptions::default();
        options.params.max_output_tokens =
            match routed_output_limit(original_cap, &spec.capabilities) {
                Ok(limit) => limit,
                Err(error) if previous.is_some() => {
                    tracing::warn!(%error, "declined fallback; retrying the admitted route");
                    return Ok(None);
                }
                Err(error) => return Err(Error::InvalidInput(error.to_string()).into()),
            };
        options.reasoning = Some(super::models::resolve_reasoning(
            requested.as_ref(),
            &profile.reasoning.default,
            spec.capabilities.reasoning(),
        )?);
        apply_wire_extensions(&mut options, &profile)?;
        let text_only = submitted.map(|_| SubmittedText);
        let engine = self
            .engine_with_layers(&spec, Some(key), gate.clone(), text_only)?
            .with_prompt_override(self.bound_prompt(key))
            .with_projection(
                self.sessions
                    .read(key, |r| {
                        r.durable
                            .active_projection
                            .clone()
                            .zip(r.live.projection_grant.clone())
                    })
                    .flatten(),
            );
        if !Arc::ptr_eq(&state, &self.configuration.active()) {
            return Err(ServiceError::Norte(Error::Other(
                "configuration changed during inference preparation; retry".to_owned(),
            )));
        }
        let automatic = self.automatic_projection(
            key,
            &profile,
            spec.capabilities.max_context(),
            state.revision(),
        );
        let revision = state.revision();
        let config = self.configuration.clone();
        let guidance = self.plugin_configuration.get().and_then(|host| {
            host.prompt_guidance(
                &profile.plugins,
                Arc::new(move || config.active().revision() == revision),
            )
        });
        let host = Arc::downgrade(self);
        let key = key.clone();
        let stationary = submitted.is_some();
        Ok(Some(engine.with_activation(
            state.revision(),
            options,
            automatic,
            guidance,
            move |revision| {
                let service = host
                    .upgrade()
                    .ok_or_else(|| Error::Other("inference service stopped".to_owned()))?;
                if service.configuration_revision() == revision
                    && (!stationary || service.plugin_configuration.get().is_none())
                {
                    return Ok(None);
                }
                if stationary {
                    return Err(Error::InvalidInput("input configuration changed".into()));
                }
                service
                    .live_engine(&key, gate.clone(), requested.clone(), None)
                    .map(Some)
                    .map_err(|e| Error::InvalidInput(e.to_string()))
            },
        )))
    }
}

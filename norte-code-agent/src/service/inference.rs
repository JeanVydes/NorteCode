//! Re-resolve host-owned execution state at each model-request boundary. No
//! mutation of durable transcript nodes or of a previously offered executor.
use super::{
    Service, ServiceError, compaction_mechanism::CompactionGate,
    configuration::RuntimeConfiguration,
};
use crate::{ModelSpec, runtime::Harness};
use norte::{
    Error,
    id::{VendorExtensionKey, WireFamily},
    model::TurnOptions,
};
use norte_code_wire::{Reasoning, SessionKey};
use std::sync::Arc;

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
    ) -> Result<Harness, ServiceError> {
        let state = self.configuration.active();
        let spec = self
            .effective_spec_at(key, &state)?
            .ok_or_else(|| self.missing_model_error_for_session(key))?;
        let profile = self.profile_for_session_in(key, &state)?;
        let mut options = TurnOptions::default();
        options.params.max_output_tokens = spec.capabilities.max_output;
        options.reasoning = Some(super::models::resolve_reasoning(
            requested.as_ref(),
            &profile.reasoning.default,
            &spec.capabilities.reasoning,
        )?);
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
        let engine = self
            .engine_with_layers(&spec, Some(key), gate.clone(), None)?
            .with_prompt_override(self.bound_prompt(key));
        if !Arc::ptr_eq(&state, &self.configuration.active()) {
            return Err(ServiceError::Norte(Error::Other(
                "configuration changed during inference preparation; retry".to_owned(),
            )));
        }
        let host = Arc::downgrade(self);
        let key = key.clone();
        Ok(
            engine.with_activation(state.revision(), options, move |revision| {
                let service = host
                    .upgrade()
                    .ok_or_else(|| Error::Other("inference service stopped".to_owned()))?;
                if service.configuration_revision() == revision {
                    return Ok(None);
                }
                service
                    .live_engine(&key, gate.clone(), requested.clone())
                    .map(Some)
                    .map_err(|e| Error::InvalidInput(e.to_string()))
            }),
        )
    }
}

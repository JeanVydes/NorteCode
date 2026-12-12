//! Composes each vendor adapter with its transport.
use super::{ModelFactory, ModelSpec, ServiceError, build_with_profile, profile};
use norte::http::{HttpClient, HttpTransport, TransportPolicy};
use norte::{Capabilities, Model, ModelId, ModelRef, ProviderId};
use norte_code_config::ProviderHttpConfig;
use std::{sync::Arc, time::Duration};

/// Builds every provider the catalogue names without installing observers.
#[derive(Clone, Copy, Debug, Default)]
pub struct VendorModels;

impl ModelFactory for VendorModels {
    fn build(
        &self,
        spec: &ModelSpec,
        capabilities: &Capabilities,
    ) -> Result<Arc<dyn Model>, ServiceError> {
        build_vendor(spec, capabilities, std::convert::identity)
    }
}

#[cfg(feature = "otel")]
impl VendorModels {
    /// Builds a factory that observes provider HTTP through the host's telemetry.
    ///
    /// No exporter is started and no trace headers are propagated. These transport
    /// observations do not write to the session statistics or the request ledger.
    #[must_use]
    pub fn with_telemetry(self, telemetry: norte::otel::Telemetry) -> impl ModelFactory {
        ObservedModels(telemetry)
    }
}

#[cfg(feature = "otel")]
struct ObservedModels(norte::otel::Telemetry);

#[cfg(feature = "otel")]
impl ObservedModels {
    fn wrap(&self, inner: Arc<dyn HttpTransport>) -> Arc<dyn HttpTransport> {
        Arc::new(norte::otel::OtelTransport::new(inner, self.0.clone()))
    }
}

#[cfg(feature = "otel")]
impl ModelFactory for ObservedModels {
    fn build(
        &self,
        spec: &ModelSpec,
        capabilities: &Capabilities,
    ) -> Result<Arc<dyn Model>, ServiceError> {
        build_vendor(spec, capabilities, |transport| self.wrap(transport))
    }
}

fn build_vendor(
    spec: &ModelSpec,
    capabilities: &Capabilities,
    decorate: impl FnOnce(Arc<dyn HttpTransport>) -> Arc<dyn HttpTransport>,
) -> Result<Arc<dyn Model>, ServiceError> {
    let key = spec.api_key.expose().to_owned();
    if spec.provider.trim().is_empty() || spec.model.trim().is_empty() {
        return Err(ServiceError::NoModelConfigured);
    }
    let provider = ProviderId::new(spec.provider.clone())?;
    let model_id = ModelId::new(spec.model.clone())?;
    let reference = ModelRef::new(provider.clone(), model_id);
    // One path for every provider: the endpoint is the one its own entry
    // named, and the profile carries the credential header the schema
    // implies. There is no branch for a vendor this build has heard of,
    // because knowing the vendor is not what makes the request work: the
    // wire is.
    let profile = profile(spec, provider, key)?;
    build_with_profile(
        spec.schema,
        reference,
        profile,
        capabilities.clone(),
        decorate(transport(&spec.http)?),
    )
}

/// Creates a native transport from the selected provider's typed HTTP policy.
fn transport(policy: &ProviderHttpConfig) -> Result<Arc<dyn HttpTransport>, ServiceError> {
    let client = HttpClient::with_policy(TransportPolicy {
        max_retries: policy.connect_max_retries,
        base: Duration::from_millis(500),
        max: Duration::from_secs(8),
        connect_timeout: Duration::from_millis(policy.connect_timeout_ms),
        request_timeout: Some(Duration::from_millis(policy.request_timeout_ms)),
        stream_idle_timeout: Some(Duration::from_millis(policy.stream_idle_timeout_ms)),
    })?;
    Ok(Arc::new(client))
}

#[cfg(all(test, feature = "otel"))]
#[path = "../../tests/unit/provider_observation.rs"]
mod observation_tests;

#[cfg(test)]
#[path = "../../tests/unit/provider_one_shot.rs"]
mod one_shot_tests;

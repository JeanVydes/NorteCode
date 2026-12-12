//! Composes each vendor adapter with its transport.
use super::budget::{BudgetedSummaryModel, Ports, SummaryRefusal};
use super::{ModelSpec, ServiceError, profile};
use norte::anthropic::AnthropicMessages;
use norte::gemini::GeminiGenerate;
use norte::http::{HttpClient, HttpTransport, TransportPolicy, VendorProfile};
use norte::openai::{OpenAiChat, OpenAiResponses};
use norte::{Capabilities, Model, ModelId, ModelRef, ProviderId};
use norte_code_config::ProviderHttpConfig;
use norte_code_wire::catalog::WireSchema;
use std::{sync::Arc, time::Duration};

/// Builds a Norte model from a [`ModelSpec`]. Tests implement this to inject a
/// scripted model.
pub trait ModelFactory: std::any::Any + Send + Sync {
    /// No arbitrary factory may supply a model for a fixed text operation.
    /// # Errors
    /// By default no factory has a classified, revocable provider port.
    #[cfg(test)]
    fn fixed_text_model(&self, _spec: &ModelSpec) -> Result<Arc<dyn Model>, ServiceError> {
        Err(ServiceError::NoModelConfigured)
    }

    /// Builds the model with the host's capability declaration.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError`] when the provider is unknown or its
    /// configuration is invalid.
    fn build(
        &self,
        spec: &ModelSpec,
        capabilities: &Capabilities,
    ) -> Result<Arc<dyn Model>, ServiceError>;

    /// A separate, one-shot native counting and generation port on this exact route.
    /// # Errors
    /// An unset port refuses; it never infers a counter or selects an alternative model.
    fn budgeted_summary(&self, _spec: &ModelSpec) -> Result<BudgetedSummaryModel, SummaryRefusal> {
        Err(SummaryRefusal::NoCounter)
    }
}

/// Builds every provider the catalogue names without installing observers.
#[derive(Clone, Copy, Debug, Default)]
pub struct VendorModels;

impl ModelFactory for VendorModels {
    fn build(
        &self,
        spec: &ModelSpec,
        capabilities: &Capabilities,
    ) -> Result<Arc<dyn Model>, ServiceError> {
        build_vendor(spec, capabilities, &spec.http, std::convert::identity).map(|p| p.model)
    }
    fn budgeted_summary(&self, spec: &ModelSpec) -> Result<BudgetedSummaryModel, SummaryRefusal> {
        one_shot(spec, std::convert::identity)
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
        build_vendor(spec, capabilities, &spec.http, |transport| {
            self.wrap(transport)
        })
        .map(|p| p.model)
    }
    fn budgeted_summary(&self, spec: &ModelSpec) -> Result<BudgetedSummaryModel, SummaryRefusal> {
        one_shot(spec, |transport| self.wrap(transport))
    }
}

fn one_shot(
    spec: &ModelSpec,
    decorate: impl FnOnce(Arc<dyn HttpTransport>) -> Arc<dyn HttpTransport>,
) -> Result<BudgetedSummaryModel, SummaryRefusal> {
    let policy = ProviderHttpConfig {
        connect_max_retries: 0,
        ..spec.http
    };
    build_vendor(spec, &spec.capabilities, &policy, decorate)
        .map_err(|_| SummaryRefusal::Unavailable)?
        .try_into()
}

fn build_vendor(
    spec: &ModelSpec,
    capabilities: &Capabilities,
    policy: &ProviderHttpConfig,
    decorate: impl FnOnce(Arc<dyn HttpTransport>) -> Arc<dyn HttpTransport>,
) -> Result<Ports, ServiceError> {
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
        decorate(transport(policy)?),
    )
}

/// Builds the adapter that speaks `schema` over `profile`, sending through
/// `transport`.
fn build_with_profile(
    schema: WireSchema,
    reference: ModelRef,
    profile: VendorProfile,
    capabilities: Capabilities,
    transport: Arc<dyn HttpTransport>,
) -> Result<Ports, ServiceError> {
    use norte::http::WireAdapter as _;
    let has_counter = profile
        .endpoint_for(&reference, norte::http::Endpoint::CountTokens)
        .is_ok();
    let ports = match schema {
        WireSchema::OpenAI => Ports::model_only(
            OpenAiChat::new(reference, profile, capabilities)?.with_transport(transport),
        ),
        WireSchema::Anthropic => Ports::counted(
            AnthropicMessages::new(reference, profile, capabilities)?.with_transport(transport),
        ),
        WireSchema::Google => Ports::counted(
            GeminiGenerate::new(reference, profile, capabilities)?.with_transport(transport),
        ),
        WireSchema::Responses => Ports::counted(
            OpenAiResponses::new(reference, profile, capabilities)?.with_transport(transport),
        ),
        WireSchema::Bedrock => Ports::counted(
            norte::bedrock::BedrockConverse::new(reference, profile, capabilities)?
                .with_transport(transport),
        ),
    };
    Ok(ports.with_count_route(has_counter))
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

#[cfg(test)]
#[path = "../../tests/unit/provider_budget.rs"]
mod budget_tests;

// Not a production recipe path: no Service dispatch is enabled by this experiment.
mod scoped;
pub(crate) use scoped::NativeGrant;

#[cfg(test)]
pub(crate) fn probe_model(
    spec: &ModelSpec,
    grant: Arc<dyn Fn() -> Option<()> + Send + Sync>,
    before: impl FnOnce(Arc<dyn HttpTransport>) -> Arc<dyn HttpTransport>,
) -> Result<Arc<dyn Model>, ServiceError> {
    let policy = ProviderHttpConfig {
        connect_max_retries: 0,
        ..spec.http
    };
    build_vendor(spec, &spec.capabilities, &policy, |inner| {
        before(Arc::new(scoped::Scoped::new(inner, move || grant())))
    })
    .map(|p| p.model)
}

pub(crate) fn sealed_model(
    spec: &ModelSpec,
    grant: NativeGrant,
) -> Result<Arc<dyn Model>, ServiceError> {
    if !grant.pinned(spec) {
        return Err(ServiceError::NoModelConfigured);
    }
    let shape = grant.clone();
    let policy = ProviderHttpConfig {
        connect_max_retries: 0,
        ..spec.http
    };
    build_vendor(spec, &spec.capabilities, &policy, |t| {
        Arc::new(scoped::Scoped::new(t, move || grant.admit()))
    })
    .map(|p| Arc::new(scoped::CheckedModel(p.model, shape)) as Arc<dyn Model>)
}

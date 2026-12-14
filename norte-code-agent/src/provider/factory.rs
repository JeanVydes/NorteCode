//! Composes each vendor adapter with its transport.
use super::budget::{BudgetedSummaryModel, Ports, SummaryRefusal};
use super::{ModelSpec, ServiceError, profile};
use norte::anthropic::AnthropicMessages;
use norte::gemini::GeminiGenerate;
use norte::http::{Endpoint, HttpClient, HttpTransport, ServiceBinding, TransportPolicy};
use norte::openai::{OpenAiChat, OpenAiResponses};
use norte::{GenerationCapabilities, Model};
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
        capabilities: &GenerationCapabilities,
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
        capabilities: &GenerationCapabilities,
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
        capabilities: &GenerationCapabilities,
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
    capabilities: &GenerationCapabilities,
    policy: &ProviderHttpConfig,
    decorate: impl FnOnce(Arc<dyn HttpTransport>) -> Arc<dyn HttpTransport>,
) -> Result<Ports, ServiceError> {
    if spec.provider.trim().is_empty() || spec.model.trim().is_empty() {
        return Err(ServiceError::NoModelConfigured);
    }
    let binding = ServiceBinding::builder(profile(spec)?)
        .transport(decorate(transport(policy)?))
        .build()?
        .bind_model(spec.model.as_str())?;
    let has_counter = binding
        .profile()
        .endpoint_for(binding.reference(), Endpoint::CountTokens)
        .is_ok();
    let capabilities = capabilities.clone();
    let ports = match spec.schema {
        WireSchema::OpenAI => Ports::model_only(OpenAiChat::new(binding, capabilities)?),
        WireSchema::Anthropic => Ports::counted(AnthropicMessages::new(binding, capabilities)?),
        WireSchema::Google => Ports::counted(GeminiGenerate::new(binding, capabilities)?),
        WireSchema::Responses => Ports::counted(OpenAiResponses::new(binding, capabilities)?),
        WireSchema::Bedrock => {
            Ports::counted(norte::bedrock::BedrockConverse::new(binding, capabilities)?)
        }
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

mod scoped;
pub(crate) use scoped::NativeGrant;

impl VendorModels {
    /// One native stream opening. The transport, not the SDK layer stack,
    /// consumes the permission before handing the request to the HTTP client.
    pub(crate) fn submitted_model<G: Send + 'static>(
        spec: &ModelSpec,
        admit: impl FnOnce() -> Option<G> + Send + 'static,
    ) -> Result<Arc<dyn Model>, ServiceError> {
        let policy = ProviderHttpConfig {
            connect_max_retries: 0,
            ..spec.http
        };
        build_vendor(spec, &spec.capabilities, &policy, |inner| {
            Arc::new(scoped::Scoped::new(inner, admit))
        })
        .map(|ports| ports.model)
    }
}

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

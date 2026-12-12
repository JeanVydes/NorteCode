//! Distribution policies. No host, model handle, credential or execution loop lives here.
#![forbid(unsafe_code)]
mod alternatives;
mod receipt;
pub use alternatives::{ConserveOutput, RequirePublicText};
use norte::ProviderErrorKind;
use norte_code_plugin_api::inference_policy::{
    CompletionDecision, CompletionInput, InferencePolicy, RecoveryDecision, RecoveryInput,
    RouteCandidate, RoutingPoint,
};
pub use receipt::RequireBalancedReceipt;

/// Default recovery honors a provider wait or uses capped exponential backoff. Initial
/// routing and schema/length rejection are both opt-in to preserve configured defaults.
#[derive(Clone, Default)]
pub struct InferenceDefaults {
    /// Prefer a known-cost route over other known-cost routes (stable operator order on ties).
    pub prefer_least_cost: bool,
    /// Reject otherwise successful public text shorter than this many characters.
    pub min_public_characters: usize,
    /// Reject output which failed an explicitly requested schema.
    pub require_valid_schema: bool,
}
impl InferencePolicy for InferenceDefaults {
    fn route(&self, at: RoutingPoint, eligible: &[RouteCandidate<'_>]) -> Option<usize> {
        if at == RoutingPoint::Start && !self.prefer_least_cost {
            return None;
        }
        let available = || {
            eligible
                .iter()
                .enumerate()
                .filter(|(_, route)| !route.attempted)
        };
        if self.prefer_least_cost {
            let cheapest = available()
                .filter_map(|(index, candidate)| candidate.cost.map(|cost| (cost, index)))
                .min();
            if let Some((_, index)) = cheapest {
                return Some(index);
            }
        }
        (at == RoutingPoint::Fallback)
            .then(|| available().next().map(|(index, _)| index))
            .flatten()
    }

    fn recover(&self, input: RecoveryInput) -> RecoveryDecision {
        use ProviderErrorKind::{ModelOverloaded, RateLimited, ServerError, Transport};
        if input.used >= input.limit
            || !matches!(
                input.failure,
                RateLimited | ModelOverloaded | ServerError | Transport
            )
        {
            return RecoveryDecision::Stop;
        }
        let delay = input.retry_after.unwrap_or_else(|| {
            let multiplier = 1_u32.checked_shl(input.used.min(20)).unwrap_or(u32::MAX);
            input.base.saturating_mul(multiplier)
        });
        RecoveryDecision::RetryAfter(delay.min(input.ceiling))
    }

    fn evaluate(&self, input: CompletionInput) -> CompletionDecision {
        if (self.require_valid_schema && input.structured_valid == Some(false))
            || input.public_characters < self.min_public_characters
        {
            CompletionDecision::Reject
        } else {
            CompletionDecision::Accept
        }
    }
}

impl norte_code_plugin_api::SessionExtension for InferenceDefaults {
    fn manifest(&self) -> norte_code_plugin_api::PluginManifest {
        let mut manifest = norte_code_plugin_api::PluginManifest::new(
            norte_code_plugin_api::PluginId::new("inference-policy"),
        );
        manifest.capabilities.extend([
            norte_code_plugin_api::PluginCapability::EvaluateInference,
            norte_code_plugin_api::PluginCapability::SelectInferenceRoute,
        ]);
        manifest
    }
    fn actions(&self) -> Vec<norte_code_plugin_api::ActionContribution> {
        Vec::new()
    }
    fn inference_policy(&self) -> Option<std::sync::Arc<dyn InferencePolicy>> {
        Some(std::sync::Arc::new(self.clone()))
    }
}

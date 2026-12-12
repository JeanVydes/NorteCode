//! Recheck the registry's live generation immediately before invoking data-only policy.
use norte_code_plugin_api::inference_policy::{
    CompletionDecision, CompletionInput, InferencePolicy, RecoveryDecision, RecoveryInput,
    RouteCandidate, RoutingPoint,
};
use norte_code_plugin_host::GenerationLease;
use std::sync::Arc;
pub(super) struct GrantedPolicy {
    pub(super) generation: GenerationLease,
    pub(super) inner: Arc<dyn InferencePolicy>,
}
impl InferencePolicy for GrantedPolicy {
    fn route(&self, at: RoutingPoint, eligible: &[RouteCandidate<'_>]) -> Option<usize> {
        let _guard = self.generation.admit().ok()?;
        self.inner.route(at, eligible)
    }
    fn recover(&self, input: RecoveryInput) -> RecoveryDecision {
        let Ok(_guard) = self.generation.admit() else {
            return RecoveryDecision::Stop;
        };
        self.inner.recover(input)
    }
    fn structured_check(&self) -> Option<norte_code_plugin_api::inference_policy::StructuredCheck> {
        let _guard = self.generation.admit().ok()?;
        self.inner.structured_check()
    }
    fn evaluate(&self, input: CompletionInput) -> CompletionDecision {
        let Ok(_guard) = self.generation.admit() else {
            return CompletionDecision::Reject;
        };
        self.inner.evaluate(input)
    }
}

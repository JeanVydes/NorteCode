//! Opt-in receipt arithmetic. Passing this check alone never settles a turn.
use norte_code_plugin_api::{
    ActionContribution, PluginCapability, PluginId, PluginManifest, SessionExtension,
    inference_policy::{
        CompletionDecision, CompletionInput, InferencePolicy, RecoveryDecision, RecoveryInput,
        RouteCandidate, RoutingPoint, StructuredCheck,
    },
};
use std::sync::Arc;

/// Require an unsigned subtotal and tax in cents to add up to the stated total.
pub struct RequireBalancedReceipt;
impl InferencePolicy for RequireBalancedReceipt {
    fn route(&self, _: RoutingPoint, _: &[RouteCandidate<'_>]) -> Option<usize> {
        None
    }
    fn recover(&self, _: RecoveryInput) -> RecoveryDecision {
        // No additional delay or veto. Host recovery limits still apply.
        RecoveryDecision::RetryAfter(std::time::Duration::ZERO)
    }
    fn structured_check(&self) -> Option<StructuredCheck> {
        Some(StructuredCheck::UnsignedSum {
            left: "subtotal_cents",
            right: "tax_cents",
            total: "total_cents",
        })
    }
    fn evaluate(&self, facts: CompletionInput) -> CompletionDecision {
        if facts.structured_valid == Some(true) {
            CompletionDecision::Accept
        } else {
            CompletionDecision::Reject
        }
    }
}
impl SessionExtension for RequireBalancedReceipt {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = PluginManifest::new(PluginId::new("require-balanced-receipt"));
        manifest
            .capabilities
            .insert(PluginCapability::EvaluateInference);
        manifest
    }
    fn actions(&self) -> Vec<ActionContribution> {
        Vec::new()
    }
    fn inference_policy(&self) -> Option<Arc<dyn InferencePolicy>> {
        Some(Arc::new(Self))
    }
}

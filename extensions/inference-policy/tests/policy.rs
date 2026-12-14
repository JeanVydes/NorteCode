//! Reproducible policy decisions, independently of any service, transport or filesystem.
use norte::ProviderErrorKind;
use norte_code_extension_inference_policy::{InferenceDefaults, RequireBalancedReceipt};
use norte_code_plugin_api::inference_policy::*;
use std::time::Duration;

#[test]
fn routing_only_selects_eligible_unattempted_routes_and_preserves_unknown_order() {
    let candidates = [
        RouteCandidate {
            label: "active",
            attempted: true,
            cost: Some(1),
        },
        RouteCandidate {
            label: "next",
            attempted: false,
            cost: Some(3),
        },
        RouteCandidate {
            label: "last",
            attempted: false,
            cost: Some(2),
        },
    ];
    let host_order = InferenceDefaults::default();
    assert_eq!(host_order.route(RoutingPoint::Start, &candidates), None);
    assert_eq!(
        host_order.route(RoutingPoint::Fallback, &candidates),
        Some(1)
    );
    let ranked = InferenceDefaults {
        prefer_least_cost: true,
        ..Default::default()
    };
    assert_eq!(ranked.route(RoutingPoint::Fallback, &candidates), Some(2));
    assert_eq!(ranked.route(RoutingPoint::Start, &[]), None);
}

#[test]
fn transient_failure_respects_limit_backoff_and_provider_hint() {
    let retry = InferenceDefaults::default();
    let point = RecoveryInput {
        failure: ProviderErrorKind::RateLimited,
        used: 1,
        limit: 2,
        base: Duration::from_millis(25),
        ceiling: Duration::from_millis(90),
        retry_after: None,
    };
    assert_eq!(
        retry.recover(point),
        RecoveryDecision::RetryAfter(Duration::from_millis(50))
    );
    assert_eq!(
        retry.recover(RecoveryInput {
            retry_after: Some(Duration::from_secs(1)),
            ..point
        }),
        RecoveryDecision::RetryAfter(point.ceiling)
    );
    assert_eq!(
        retry.recover(RecoveryInput { used: 2, ..point }),
        RecoveryDecision::Stop
    );
    assert_eq!(
        retry.recover(RecoveryInput {
            failure: ProviderErrorKind::Authentication,
            ..point
        }),
        RecoveryDecision::Stop
    );
}

#[test]
fn completion_checks_are_local_to_the_requesting_policy() {
    let defaults = InferenceDefaults::default();
    let minimum = InferenceDefaults {
        min_public_characters: 3,
        ..Default::default()
    };
    let receipt = RequireBalancedReceipt;
    let evaluate = |policy: &dyn InferencePolicy, valid: bool| {
        policy.evaluate(CompletionInput {
            public_characters: 2,
            structured_valid: policy.structured_check().map(|_| valid),
        })
    };
    assert!(defaults.structured_check().is_none());
    assert!(minimum.structured_check().is_none());
    assert!(receipt.structured_check().is_some());
    assert_eq!(evaluate(&defaults, false), CompletionDecision::Accept);
    assert_eq!(evaluate(&minimum, true), CompletionDecision::Reject);
    assert_eq!(evaluate(&receipt, false), CompletionDecision::Reject);
    assert_eq!(evaluate(&receipt, true), CompletionDecision::Accept);
    assert_eq!(
        receipt.evaluate(CompletionInput {
            public_characters: 2,
            structured_valid: None,
        }),
        CompletionDecision::Reject
    );
}

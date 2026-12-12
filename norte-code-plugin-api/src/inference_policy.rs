//! Data-only proposals at host-owned routing, recovery and completion boundaries.
//! No port here can invoke a model, read credentials, publish a terminal or execute a retry.
use norte::ProviderErrorKind;
use std::time::Duration;

/// Candidate from a fresh operator-authorized catalogue snapshot. The host resolves
/// indices against that same snapshot; display names do not select a destination.
#[derive(Clone, Copy, Debug)]
pub struct RouteCandidate<'a> {
    /// Operator-defined route label (not an endpoint).
    pub label: &'a str,
    /// Whether this route was already attempted within the present retry budget.
    pub attempted: bool,
    /// Optional declared relative cost in the same unit for this candidate set.
    pub cost: Option<u64>,
}

/// What the host is trying to resolve in this call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoutingPoint {
    /// Initial selection. Keep the host route unless policy has a justified alternative.
    Start,
    /// A host-admitted recovery attempt. Previously failed routes remain identifiable.
    Fallback,
}

/// Read-only inputs to a retry decision; no raw provider message or credentials.
#[derive(Clone, Copy, Debug)]
pub struct RecoveryInput {
    /// Normalized SDK error kind.
    pub failure: ProviderErrorKind,
    /// Retries already consumed on this turn (excluding initial request).
    pub used: u32,
    /// Hard maximum supplied by the host.
    pub limit: u32,
    /// Configured initial fallback delay.
    pub base: Duration,
    /// Configured maximum delay.
    pub ceiling: Duration,
    /// Duration actually supplied by the provider, if any.
    pub retry_after: Option<Duration>,
}

/// A proposal only. Even a retry proposal never circumvents host admission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryDecision {
    /// No retry is appropriate under this policy.
    Stop,
    /// Wait no less than this amount subject to the host's maximum.
    RetryAfter(Duration),
}

/// A bounded check on public final output. Only its boolean result crosses back
/// to the policy. Field names must be distinct ASCII identifiers of at most 64 bytes.
#[derive(Clone, Copy, Debug)]
pub enum StructuredCheck {
    /// Exactly three unsigned integer fields; addition must not overflow.
    UnsignedSum {
        /// First addend.
        left: &'static str,
        /// Second addend.
        right: &'static str,
        /// Expected sum.
        total: &'static str,
    },
}

/// Metadata for a final assistant result, before its host-owned settlement.
#[derive(Clone, Copy, Debug)]
pub struct CompletionInput {
    /// Character count of public assistant text, not reasoning or tool arguments.
    pub public_characters: usize,
    /// Whether the structured requirement was verified, absent when none was requested.
    pub structured_valid: Option<bool>,
}

/// Evaluation may tighten acceptance, never declare a failed/cancelled turn successful.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionDecision {
    /// No additional objection; normal host finalization still applies.
    Accept,
    /// The result did not meet the configured criterion.
    Reject,
}

/// Pure policies receive typed facts and suggest behavior. Registration and authority are host-owned.
pub trait InferencePolicy: Send + Sync {
    /// Index into this exact slice. None leaves the already authorized selection unchanged.
    fn route(&self, at: RoutingPoint, eligible: &[RouteCandidate<'_>]) -> Option<usize>;
    /// Select whether and how to wait for a host-admitted retry.
    fn recover(&self, input: RecoveryInput) -> RecoveryDecision;
    /// Optional check to perform on this policy's behalf before evaluation.
    fn structured_check(&self) -> Option<StructuredCheck> {
        None
    }
    /// Evaluate an otherwise complete result without acquiring turn authority.
    fn evaluate(&self, input: CompletionInput) -> CompletionDecision;
}

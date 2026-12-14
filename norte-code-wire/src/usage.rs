//! The portable usage total a session export carries.

use serde::{Deserialize, Serialize};

/// Session-scoped accounting read. There is no global variant.
pub const SESSION_USAGE_OPERATION: &str = "norte.session.usage";
/// Exact contract version for the session accounting read.
pub const SESSION_USAGE_VERSION: &str = "1";

/// The authorized attachment determines the session; the body has no selector.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionUsageRequest {}

/// What a session spent, as an export bundle records it.
///
/// Every counter is a plain total over the session's requests, and the cost is
/// a currency and an amount rather than a bare number: a reader that shows it
/// has to say which currency it is, and a bundle that leaves it out is one an
/// importer cannot interpret.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UsageTotal {
    /// Prompt tokens sent, summed over the session's requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    /// Answer tokens produced, summed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    /// Prompt tokens the provider served from its cache, read and written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_tokens: Option<u64>,
    /// Reasoning tokens, when the provider reported them apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    /// Tool calls the session made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<u64>,
    /// Time spent waiting on providers, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// What it cost, in the currency the provider billed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<UsageCost>,
    /// Counters that have no field of their own, such as how many requests were
    /// made and how many of them reported no cost.
    #[serde(default, skip_serializing_if = "UsageExtra::is_empty")]
    pub extra: UsageExtra,
}

/// A cost, as an amount and the currency it is in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UsageCost {
    /// The amount, in `currency`.
    pub amount: f64,
    /// The currency code, `USD` for every provider this build speaks to.
    pub currency: String,
}

/// The usage counters that are not part of the portable totals.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UsageExtra {
    /// Model requests the session made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<u64>,
    /// Requests that carried no cost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpriced_requests: Option<u64>,
}

impl UsageExtra {
    /// Whether it carries nothing, so a bundle can leave it out.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.requests.is_none() && self.unpriced_requests.is_none()
    }
}

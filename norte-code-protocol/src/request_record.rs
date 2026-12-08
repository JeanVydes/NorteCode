//! One provider request, as the telemetry ledger keeps it.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How one request ended.
///
/// It is the wire's own status: the event that carries telemetry names the
/// same set of outcomes, so the row and the payload cannot drift apart.
pub use norte_code_wire::RequestStatus;

/// One provider request, with everything a local telemetry report needs.
///
/// A request row is written even when the provider fails, so the report counts
/// attempts rather than only billed answers. Token and cost fields stay
/// optional: `None` means the provider did not report that counter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RequestRecord {
    /// A stable request id.
    pub id: String,
    /// The logical session key.
    pub session: String,
    /// The Norte session the request belongs to.
    pub norte_session: String,
    /// The turn inside that session.
    pub turn: u64,
    /// The provider id.
    pub provider: String,
    /// The model id.
    pub model: String,
    /// The base `URL` the request went to, when the provider declares one.
    ///
    /// A column rather than a metadata key because it is grouped and filtered
    /// on: one provider id can serve from more than one endpoint, and a latency
    /// change is worth attributing to one of them.
    pub endpoint: Option<String>,
    /// When the request started.
    pub started_at: DateTime<Utc>,
    /// How long the request took, including streaming.
    pub duration_ms: u64,
    /// Time to the first output event, including text, reasoning, tool, or media output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<u64>,
    /// Time to the first visible text or refusal delta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_text_ms: Option<u64>,
    /// Time to the last answer delta, when one arrived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_token_ms: Option<u64>,
    /// HTTP status returned for the request, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    /// Connection retries performed before the response, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_count: Option<u32>,
    /// Number of output chunks observed in the stream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_chunk_count: Option<u64>,
    /// Longest observed gap between output chunks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_inter_chunk_gap_ms: Option<u64>,
    /// Model name reported by the response when it differs from the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
    /// Prompt tokens the provider reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    /// Answer tokens the provider reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    /// Reasoning tokens the provider reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    /// Prompt tokens served from the provider cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    /// Prompt tokens written to the provider cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    /// A local bytes/4 estimate, used only when usage is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_input_tokens: Option<u64>,
    /// Whether the provider served any prompt token from cache.
    pub cache_hit: bool,
    /// Tools the model called in this request, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<String>,
    /// The reasoning setting the request carried.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    /// Whether the command sandbox was enabled for this request's run.
    #[serde(default)]
    pub sandbox: bool,
    /// Whether that sandbox allowed network access.
    #[serde(default)]
    pub sandbox_network: bool,
    /// The generation parameters the request carried.
    #[serde(default)]
    pub params: Value,
    /// The vendor extensions the request carried.
    #[serde(default)]
    pub extensions: Value,
    /// Anything else the host measured.
    #[serde(default)]
    pub metadata: Value,
    /// The cost the provider reported, in USD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// Why generation stopped, as the wire named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<norte_code_wire::FinishReason>,
    /// How the request ended.
    pub status: RequestStatus,
    /// The provider or transport error, when the request failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The kind of provider failure, when the request failed.
    ///
    /// The typed half of `error`: a report should count rate limits without
    /// parsing messages.
    pub error_kind: Option<norte_code_wire::ErrorKind>,
    /// How long the provider asked the caller to wait before retrying.
    pub retry_after_ms: Option<u64>,
}

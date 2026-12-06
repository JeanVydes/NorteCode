//! The request telemetry ledger.
//!
//! Every column is filterable and orderable through a query, which is why the
//! counters are columns and not entries of the metadata JSON.

use sea_orm::entity::prelude::*;

/// The `requests` table.
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "requests")]
pub struct Model {
    /// A stable request id.
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: String,
    /// The logical session key.
    pub session: String,
    /// The Norte session the request belongs to.
    pub norte_session: String,
    /// The turn inside that session.
    pub turn: i64,
    /// The provider id.
    pub provider: String,
    /// The model id.
    pub model: String,
    /// The base `URL` the request went to.
    pub endpoint: Option<String>,
    /// When the request started, as RFC 3339.
    pub started_at: String,
    /// How long it took.
    pub duration_ms: i64,
    /// Time to the first output event.
    pub first_token_ms: Option<i64>,
    /// Time to the first visible text.
    pub first_text_ms: Option<i64>,
    /// Time to the last answer delta.
    pub last_token_ms: Option<i64>,
    /// The HTTP status, when there was one.
    pub http_status: Option<i64>,
    /// Connection retries before the response.
    pub retry_count: Option<i64>,
    /// Output chunks observed in the stream.
    pub stream_chunk_count: Option<i64>,
    /// Longest gap between output chunks.
    pub max_inter_chunk_gap_ms: Option<i64>,
    /// The model name the response reported.
    pub resolved_model: Option<String>,
    /// Prompt tokens.
    pub input_tokens: Option<i64>,
    /// Answer tokens.
    pub output_tokens: Option<i64>,
    /// Reasoning tokens.
    pub reasoning_tokens: Option<i64>,
    /// Prompt tokens served from cache.
    pub cache_read_tokens: Option<i64>,
    /// Prompt tokens written to cache.
    pub cache_write_tokens: Option<i64>,
    /// A local estimate used when usage is missing.
    pub estimated_input_tokens: Option<i64>,
    /// Whether any prompt token came from cache.
    pub cache_hit: bool,
    /// Tools the model called, as JSON.
    pub tool_calls: String,
    /// The reasoning setting the request carried.
    pub reasoning: Option<String>,
    /// The generation parameters, as JSON.
    pub params: String,
    /// The vendor extensions, as JSON.
    pub extensions: String,
    /// Anything else the host measured, as JSON.
    pub metadata: String,
    /// The cost the provider reported.
    pub cost_usd: Option<f64>,
    /// Why generation stopped.
    pub finish_reason: Option<String>,
    /// How the request ended.
    pub status: String,
    /// The provider or transport error.
    pub error: Option<String>,
    /// The kind of provider failure.
    pub error_kind: Option<String>,
    /// How long the provider asked the caller to wait.
    pub retry_after_ms: Option<i64>,
    /// Whether the command sandbox was enabled.
    pub sandbox: bool,
    /// Whether that sandbox allowed network access.
    pub sandbox_network: bool,
}

/// No relation is declared.
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

/// Parse the stored status through the wire's enum.
impl Model {
    /// How the request ended, as the protocol names it.
    ///
    /// # Errors
    ///
    /// Returns the parse error when the column holds a word this build does
    /// not know: a row written by a newer build is a thing to report, not to
    /// count as an error.
    pub fn status(&self) -> serde_json::Result<norte_code_wire::RequestStatus> {
        serde_json::from_value(serde_json::Value::String(self.status.clone()))
    }
}

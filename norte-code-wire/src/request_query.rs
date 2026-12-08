//! Filtering, ordering and paging the request ledger.
//!
//! Every column of a request row can be filtered, the result can be ordered by
//! any of them, and it is paged with `limit` and `offset`. The words are the
//! ones a person types on the command line, so each filter names a column and a
//! match: an exact value, a `prefix`, a range, or `contains` for text.

use serde::{Deserialize, Serialize};

/// How a filter compares against a column.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Match {
    /// The column equals the value.
    Eq(String),
    /// The column starts with the value.
    Prefix(String),
    /// The column contains the value.
    Contains(String),
    /// The column is at least this value.
    Min(String),
    /// The column is at most this value.
    Max(String),
    /// The column is one of these values.
    In(Vec<String>),
    /// The column is null.
    Null,
    /// The column is not null.
    NotNull,
}

impl Match {
    /// Reads one `column=value` word.
    ///
    /// `value` may be `~text` for a contains, `text*` for a prefix,
    /// `>=n`/`<=n` for a range, `a|b` for one of several, or `null`/`!null`.
    #[must_use]
    pub fn parse(value: &str) -> Self {
        if value == "null" {
            return Self::Null;
        }
        if value == "!null" {
            return Self::NotNull;
        }
        if let Some(rest) = value.strip_prefix(">=") {
            return Self::Min(rest.to_owned());
        }
        if let Some(rest) = value.strip_prefix("<=") {
            return Self::Max(rest.to_owned());
        }
        if let Some(rest) = value.strip_prefix('~') {
            return Self::Contains(rest.to_owned());
        }
        if let Some(rest) = value.strip_suffix('*') {
            return Self::Prefix(rest.to_owned());
        }
        if value.contains('|') {
            return Self::In(value.split('|').map(str::to_owned).collect());
        }
        Self::Eq(value.to_owned())
    }
}

/// A column a request row query may filter or order by.
///
/// It is the one place the set is declared: the name a query writes, the SQL
/// expression it stands for and whether it holds a number all come from this
/// enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    /// The `id` column.
    Id,
    /// The `session` column.
    Session,
    /// The `norte_session` column.
    NorteSession,
    /// The `turn` column.
    /// It holds a number.
    Turn,
    /// The `provider` column.
    Provider,
    /// The `model` column.
    Model,
    /// The `endpoint` column.
    Endpoint,
    /// The `started_at` column.
    StartedAt,
    /// The `duration_ms` column.
    /// It holds a number.
    DurationMs,
    /// The `first_token_ms` column.
    /// It holds a number.
    FirstTokenMs,
    /// The `first_text_ms` column.
    /// It holds a number.
    FirstTextMs,
    /// The `last_token_ms` column.
    /// It holds a number.
    LastTokenMs,
    /// The `http_status` column.
    /// It holds a number.
    HttpStatus,
    /// The `retry_count` column.
    /// It holds a number.
    RetryCount,
    /// The `stream_chunk_count` column.
    /// It holds a number.
    StreamChunkCount,
    /// The `max_inter_chunk_gap_ms` column.
    /// It holds a number.
    MaxInterChunkGapMs,
    /// The `resolved_model` column.
    ResolvedModel,
    /// The `input_tokens` column.
    /// It holds a number.
    InputTokens,
    /// The `output_tokens` column.
    /// It holds a number.
    OutputTokens,
    /// The `reasoning_tokens` column.
    /// It holds a number.
    ReasoningTokens,
    /// The `cache_read_tokens` column.
    /// It holds a number.
    CacheReadTokens,
    /// The `cache_write_tokens` column.
    /// It holds a number.
    CacheWriteTokens,
    /// The `estimated_input_tokens` column.
    /// It holds a number.
    EstimatedInputTokens,
    /// The `cache_hit` column.
    /// It holds a number.
    CacheHit,
    /// The `tool_calls` column.
    ToolCalls,
    /// The `reasoning` column.
    Reasoning,
    /// The `params` column.
    Params,
    /// The `extensions` column.
    Extensions,
    /// The `metadata` column.
    Metadata,
    /// The `cost_usd` column.
    /// It holds a number.
    CostUsd,
    /// The `finish_reason` column.
    FinishReason,
    /// The `status` column.
    Status,
    /// The `error` column.
    Error,
    /// The `error_kind` column.
    ErrorKind,
    /// The `retry_after_ms` column.
    /// It holds a number.
    RetryAfterMs,
    /// The `sandbox` column.
    /// It holds a number.
    Sandbox,
    /// The `sandbox_network` column.
    /// It holds a number.
    SandboxNetwork,
}

impl Column {
    /// Every column, in the order the ledger lists them.
    pub const ALL: &[Self] = &[
        Self::Id,
        Self::Session,
        Self::NorteSession,
        Self::Turn,
        Self::Provider,
        Self::Model,
        Self::Endpoint,
        Self::StartedAt,
        Self::DurationMs,
        Self::FirstTokenMs,
        Self::FirstTextMs,
        Self::LastTokenMs,
        Self::HttpStatus,
        Self::RetryCount,
        Self::StreamChunkCount,
        Self::MaxInterChunkGapMs,
        Self::ResolvedModel,
        Self::InputTokens,
        Self::OutputTokens,
        Self::ReasoningTokens,
        Self::CacheReadTokens,
        Self::CacheWriteTokens,
        Self::EstimatedInputTokens,
        Self::CacheHit,
        Self::ToolCalls,
        Self::Reasoning,
        Self::Params,
        Self::Extensions,
        Self::Metadata,
        Self::CostUsd,
        Self::FinishReason,
        Self::Status,
        Self::Error,
        Self::ErrorKind,
        Self::RetryAfterMs,
        Self::Sandbox,
        Self::SandboxNetwork,
    ];

    /// The name a query writes.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Id => "id",
            Self::Session => "session",
            Self::NorteSession => "norte_session",
            Self::Turn => "turn",
            Self::Provider => "provider",
            Self::Model => "model",
            Self::Endpoint => "endpoint",
            Self::StartedAt => "started_at",
            Self::DurationMs => "duration_ms",
            Self::FirstTokenMs => "first_token_ms",
            Self::FirstTextMs => "first_text_ms",
            Self::LastTokenMs => "last_token_ms",
            Self::HttpStatus => "http_status",
            Self::RetryCount => "retry_count",
            Self::StreamChunkCount => "stream_chunk_count",
            Self::MaxInterChunkGapMs => "max_inter_chunk_gap_ms",
            Self::ResolvedModel => "resolved_model",
            Self::InputTokens => "input_tokens",
            Self::OutputTokens => "output_tokens",
            Self::ReasoningTokens => "reasoning_tokens",
            Self::CacheReadTokens => "cache_read_tokens",
            Self::CacheWriteTokens => "cache_write_tokens",
            Self::EstimatedInputTokens => "estimated_input_tokens",
            Self::CacheHit => "cache_hit",
            Self::ToolCalls => "tool_calls",
            Self::Reasoning => "reasoning",
            Self::Params => "params",
            Self::Extensions => "extensions",
            Self::Metadata => "metadata",
            Self::CostUsd => "cost_usd",
            Self::FinishReason => "finish_reason",
            Self::Status => "status",
            Self::Error => "error",
            Self::ErrorKind => "error_kind",
            Self::RetryAfterMs => "retry_after_ms",
            Self::Sandbox => "sandbox",
            Self::SandboxNetwork => "sandbox_network",
        }
    }

    /// The SQL expression, for the columns not stored under their own name.
    #[must_use]
    pub fn sql(self) -> &'static str {
        match self {
            Self::Id
            | Self::Session
            | Self::NorteSession
            | Self::Turn
            | Self::Provider
            | Self::Model
            | Self::Endpoint
            | Self::StartedAt
            | Self::DurationMs
            | Self::FirstTokenMs
            | Self::FirstTextMs
            | Self::LastTokenMs
            | Self::HttpStatus
            | Self::RetryCount
            | Self::StreamChunkCount
            | Self::MaxInterChunkGapMs
            | Self::ResolvedModel
            | Self::InputTokens
            | Self::OutputTokens
            | Self::ReasoningTokens
            | Self::CacheReadTokens
            | Self::CacheWriteTokens
            | Self::EstimatedInputTokens
            | Self::CacheHit
            | Self::ToolCalls
            | Self::Reasoning
            | Self::Params
            | Self::Extensions
            | Self::Metadata
            | Self::CostUsd
            | Self::FinishReason
            | Self::Status
            | Self::Error
            | Self::ErrorKind
            | Self::RetryAfterMs
            | Self::Sandbox
            | Self::SandboxNetwork => self.as_str(),
        }
    }

    /// Whether it holds a number, so a range compares numerically.
    #[must_use]
    pub fn numeric(self) -> bool {
        match self {
            Self::Id
            | Self::Session
            | Self::NorteSession
            | Self::Provider
            | Self::Model
            | Self::Endpoint
            | Self::StartedAt
            | Self::ResolvedModel
            | Self::ToolCalls
            | Self::Reasoning
            | Self::Params
            | Self::Extensions
            | Self::Metadata
            | Self::FinishReason
            | Self::Status
            | Self::Error
            | Self::ErrorKind => false,
            Self::Turn
            | Self::DurationMs
            | Self::FirstTokenMs
            | Self::FirstTextMs
            | Self::LastTokenMs
            | Self::HttpStatus
            | Self::RetryCount
            | Self::StreamChunkCount
            | Self::MaxInterChunkGapMs
            | Self::InputTokens
            | Self::OutputTokens
            | Self::ReasoningTokens
            | Self::CacheReadTokens
            | Self::CacheWriteTokens
            | Self::EstimatedInputTokens
            | Self::CacheHit
            | Self::CostUsd
            | Self::RetryAfterMs
            | Self::Sandbox
            | Self::SandboxNetwork => true,
        }
    }
}

impl std::fmt::Display for Column {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl Serialize for Column {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Column {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        name.parse().map_err(serde::de::Error::custom)
    }
}

impl std::str::FromStr for Column {
    type Err = UnknownColumn;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .iter()
            .copied()
            .find(|column| column.as_str() == name)
            .ok_or_else(|| UnknownColumn {
                column: name.to_owned(),
                columns: names(),
            })
    }
}

/// Every column name, joined for an error message.
#[must_use]
pub fn names() -> String {
    Column::ALL
        .iter()
        .map(|column| column.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// A query naming a column that does not exist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownColumn {
    /// The name that was asked for.
    pub column: String,
    /// The names that exist.
    pub columns: String,
}

impl std::fmt::Display for UnknownColumn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "unknown column `{}`; the columns are: {}",
            self.column, self.columns
        )
    }
}

impl std::error::Error for UnknownColumn {}

/// One filter: a column and how to match it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    /// The column.
    pub column: Column,
    /// The comparison.
    pub match_: Match,
}

/// One ordering: a column and whether it goes down.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Order {
    /// The column.
    pub column: Column,
    /// True for descending, false for ascending.
    pub descending: bool,
}

impl Order {
    /// Reads `column` or `-column`.
    ///
    /// # Errors
    ///
    /// Returns [`UnknownColumn`] when the word names no column.
    pub fn parse(word: &str) -> Result<Self, UnknownColumn> {
        let (column, descending) = match word.strip_prefix('-') {
            Some(column) => (column, true),
            None => (word, false),
        };
        Ok(Self {
            column: column.parse()?,
            descending,
        })
    }
}

/// What a request-ledger query asks for.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RequestQuery {
    /// Every filter, combined with AND.
    #[serde(default)]
    pub filters: Vec<Filter>,
    /// The order, first to last; empty is oldest first.
    #[serde(default)]
    pub order: Vec<Order>,
    /// How many rows to return; `None` is every row.
    #[serde(default)]
    pub limit: Option<u64>,
    /// How many rows to skip.
    #[serde(default)]
    pub offset: Option<u64>,
}

#[cfg(test)]
#[path = "../tests/unit/request_query.rs"]
mod tests;

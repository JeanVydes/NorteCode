//! The closed sets a stored request row records.

use serde::{Deserialize, Serialize};

/// Why generation stopped, as the engine named it.
///
/// The engine's reason is an enum, so the row keeps one too instead of its
/// label: a report matches a variant, and a reason this build does not know
/// still round-trips through [`Self::Other`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinishReason {
    /// The model finished its answer.
    #[default]
    Stop,
    /// It stopped to call tools.
    ToolCalls,
    /// It hit the token limit.
    Length,
    /// A content filter stopped it.
    ContentFilter,
    /// It refused.
    Refusal,
    /// The caller cancelled it.
    Cancelled,
    /// Anything else, under the engine's own word.
    Other(String),
}

impl FinishReason {
    /// The word a person reads.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Stop => "stop",
            Self::ToolCalls => "tool_calls",
            Self::Length => "length",
            Self::ContentFilter => "content_filter",
            Self::Refusal => "refusal",
            Self::Cancelled => "cancelled",
            Self::Other(other) => other,
        }
    }
}

impl std::fmt::Display for FinishReason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// The typed kind of a provider failure.
///
/// A report should count rate limits without parsing error messages, so the
/// row keeps the variant beside the text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    /// The provider asked the caller to slow down.
    RateLimited,
    /// The account is out of quota.
    QuotaExceeded,
    /// The request was malformed.
    InvalidRequest,
    /// The credentials were refused.
    Authentication,
    /// The key may not do this.
    Permission,
    /// The model or endpoint does not exist.
    NotFound,
    /// A content filter refused it.
    ContentFilter,
    /// The model is overloaded.
    ModelOverloaded,
    /// The provider failed.
    ServerError,
    /// The connection failed.
    Transport,
    /// The answer could not be decoded.
    Decode,
    /// The caller cancelled it.
    Cancelled,
    /// Anything else, under the engine's own word.
    Other(String),
}

impl ErrorKind {
    /// The word a person reads.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::RateLimited => "rate_limited",
            Self::QuotaExceeded => "quota_exceeded",
            Self::InvalidRequest => "invalid_request",
            Self::Authentication => "authentication",
            Self::Permission => "permission",
            Self::NotFound => "not_found",
            Self::ContentFilter => "content_filter",
            Self::ModelOverloaded => "model_overloaded",
            Self::ServerError => "server_error",
            Self::Transport => "transport",
            Self::Decode => "decode",
            Self::Cancelled => "cancelled",
            Self::Other(other) => other,
        }
    }
}

impl std::fmt::Display for ErrorKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

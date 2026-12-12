//! The REST surface of a Norte Code host, as one closed endpoint catalog.
//!
//! Every client — the app today, any other tomorrow — builds requests through
//! [`Endpoint`] and never spells a path or owns a request shape. The shapes
//! that cross the wire live in `norte-code-wire`; this module binds them to a
//! method and a path and executes them.

mod catalog;
mod client;
mod conversation;
mod conversation_commands;
mod cost;
mod discovery;
mod endpoint;
mod history;
mod import;
mod mcp;
mod plugins;
mod prompt_submission;
pub(crate) mod response;
mod secrets;
mod sessions;
mod shared;
mod skills;
mod types;

pub use client::RestClient;
pub use conversation_commands::CLIENT_NAME;
pub use endpoint::{
    CreateSessionRequest, Endpoint, RenameSessionRequest, SessionEventsRequest, TelemetryQuery,
};
pub use import::{ImportPreview, ImportedSession};
pub use prompt_submission::PromptSubmission;
pub use types::*;

use raep_types::Envelope;
use serde::Deserialize;
use serde_json::Value;

use crate::host_error::HostError;

/// What went wrong talking to the host.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    /// The configured base URL is not an HTTP(S) URL.
    #[error("Invalid server URL: {0}")]
    InvalidUrl(String),
    /// The request did not complete.
    #[error("Request failed: {0}")]
    Request(String),
    /// The host answered with a non-success status.
    #[error("Server returned HTTP {0}")]
    HttpStatus(u16),
    /// The host refused the request and said why.
    #[error("The host refused the request: {0}")]
    Host(HostError),
    /// The answer did not match the shape the endpoint declares, or was
    /// larger than this client accepts.
    #[error("Invalid response: {0}")]
    InvalidResponse(String),
    /// The server sent an SSE frame this client could not read.
    ///
    /// A dropped frame is not the same as one that never arrived: the stream
    /// carries sequences, so the caller learns which one was lost and can
    /// recover by replay instead of showing a silent gap.
    #[error("Stream frame lost: {0}")]
    LostFrame(String),
}

impl ApiError {
    /// Whether the host says the session is not attached.
    ///
    /// The host answers that way when the session was detached while the
    /// client still believed it held the attachment. Attaching again and
    /// sending the request once more recovers from it.
    #[must_use]
    pub fn is_session_not_attached(&self) -> bool {
        matches!(self, Self::Host(error) if error.is_session_not_attached())
    }

    /// Whether the host says another client controls the session.
    #[must_use]
    pub fn is_session_busy(&self) -> bool {
        matches!(self, Self::Host(error) if error.is_session_busy())
    }
}

/// The error body the host writes when it rejects a request.
#[derive(Clone, Debug, Deserialize)]
pub struct RemoteError {
    /// Written for the person reading it.
    #[serde(default)]
    pub message: String,
}

/// The answer to one command frame.
#[derive(Clone, Debug, Deserialize)]
pub struct CommandResponse {
    /// Whether the host accepted the frame.
    pub accepted: bool,
    /// The events the command produced.
    #[serde(default)]
    pub events: Vec<Envelope<Value>>,
    /// Why the host rejected it, when it did.
    #[serde(default)]
    pub error: Option<RemoteError>,
}

/// The current time in milliseconds since the epoch.
///
/// # Errors
///
/// Returns [`ApiError::InvalidResponse`] when the clock is outside the range a
/// frame timestamp can carry.
pub fn now_millis() -> Result<i64, ApiError> {
    #[cfg(target_arch = "wasm32")]
    {
        let timestamp = js_sys::Date::now();
        if !timestamp.is_finite() {
            return Err(ApiError::InvalidResponse(
                "The browser clock returned an invalid timestamp.".to_owned(),
            ));
        }
        timestamp.round().to_string().parse().map_err(|error| {
            ApiError::InvalidResponse(format!("Could not read the browser clock: {error}"))
        })
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| ApiError::InvalidResponse(error.to_string()))
            .and_then(|duration| {
                i64::try_from(duration.as_millis())
                    .map_err(|error| ApiError::InvalidResponse(error.to_string()))
            })
    }
}

impl CommandResponse {
    /// The rejection message, or a generic one.
    #[must_use]
    pub fn error_message(&self) -> String {
        self.error.as_ref().map_or_else(
            || "RAEP command failed".to_owned(),
            |error| error.message.clone(),
        )
    }
}

#[cfg(test)]
#[path = "../../tests/unit/api.rs"]
mod tests;

/// The value at one key of a JSON object, or `Null` when it is not there.
///
/// Indexing a `Value` panics on an array with a string key; this answers the
/// same question without that possibility.
pub(crate) fn field<'a>(value: &'a serde_json::Value, key: &str) -> &'a serde_json::Value {
    value.get(key).unwrap_or(&serde_json::Value::Null)
}

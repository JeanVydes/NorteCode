//! Size-bounded RAEP response bodies and structured host refusals.

use super::{ApiError, RemoteError};
use crate::host_error::HostError;
use futures_util::StreamExt as _;
use serde::Deserialize;
use serde::de::DeserializeOwned;

/// The largest error body read from a failed response.
///
/// The server's own error documents are small; a body past this is not one of
/// them, and reading it would let a broken or hostile server grow the client's
/// memory with the size of its answer.
const MAX_ERROR_BODY_BYTES: usize = 64 * 1024;

/// The largest artifact this client downloads in one response.
///
/// The host enforces its own upload limit, but a client cannot trust a remote
/// server to apply it: this is the bound the client itself holds.
pub(super) const MAX_DOWNLOAD_BYTES: usize = 64 * 1024 * 1024;

pub(super) fn request_error(error: &reqwest::Error) -> ApiError {
    ApiError::Request(error.to_string())
}

pub(crate) async fn decode<T: DeserializeOwned>(
    response: reqwest::Response,
) -> Result<T, ApiError> {
    let status = response.status();
    if !status.is_success() {
        return Err(status_error(response).await);
    }
    serde_json::from_slice::<T>(&bounded_bytes(response, MAX_DOWNLOAD_BYTES).await?)
        .map_err(|error| ApiError::InvalidResponse(error.to_string()))
}

pub(crate) async fn status_error(response: reqwest::Response) -> ApiError {
    let status = response.status().as_u16();
    let detail = bounded_text(response, MAX_ERROR_BODY_BYTES).await;
    if let Some(error) = HostError::parse(&detail) {
        return ApiError::Host(error);
    }
    let message = serde_json::from_str::<RemoteErrorResponse>(&detail)
        .ok()
        .and_then(|body| body.error)
        .map(|error| error.message)
        .filter(|message| !message.trim().is_empty());
    match message {
        Some(message) => ApiError::InvalidResponse(message),
        None if detail.trim().is_empty() => ApiError::HttpStatus(status),
        None => ApiError::InvalidResponse(format!("HTTP {status}: {detail}")),
    }
}

/// Reads a response body as text, keeping at most `limit` bytes.
///
/// The body is cut at the limit rather than refused: an error message that is
/// too long is still worth its beginning, and the cut is marked so nobody
/// mistakes it for the whole answer.
async fn bounded_text(response: reqwest::Response, limit: usize) -> String {
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else {
            return String::from_utf8_lossy(&bytes).into_owned();
        };
        let room = limit.saturating_sub(bytes.len());
        let kept = chunk.get(..chunk.len().min(room)).unwrap_or(&chunk[..]);
        bytes.extend_from_slice(kept);
        if bytes.len() >= limit {
            bytes.extend_from_slice(b"[truncated]");
            break;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Reads a body incrementally, refusing one larger than `limit`.
pub(crate) async fn bounded_bytes(
    response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, ApiError> {
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| request_error(&error))?;
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err(ApiError::InvalidResponse(format!(
                "the response is larger than the {limit}-byte limit"
            )));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[derive(Deserialize)]
struct RemoteErrorResponse {
    #[serde(default)]
    error: Option<RemoteError>,
}

//! The REST client: one base URL, one token, one HTTP client.

use futures_util::StreamExt as _;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use raep_types::{Envelope, FrameType};

use norte_code_wire::{ClientRequest, ClientRequestKind};

use super::endpoint::SessionEventsRequest;
use super::{ApiError, CommandResponse, Endpoint, RemoteError, now_millis};
use crate::host_error::HostError;
/// The REST side of a Norte Code host.
///
/// It owns the base URL, the bearer token and one HTTP client. Streaming is
/// the platform's job: the frame decoder is shared, the socket is not.
#[derive(Clone)]
pub struct RestClient {
    pub(crate) http: reqwest::Client,
    base_url: String,
    bearer_token: Option<String>,
    client_id: String,
}

impl RestClient {
    /// Creates a client for a server root such as `http://127.0.0.1:8787`.
    ///
    /// # Errors
    ///
    /// Returns [`ApiError::InvalidUrl`] when the URL is not HTTP(S) or carries
    /// a query or fragment.
    pub fn new(base_url: &str, bearer_token: &str) -> Result<Self, ApiError> {
        let trimmed = base_url.trim();
        let parsed = reqwest::Url::parse(trimmed)
            .map_err(|error| ApiError::InvalidUrl(error.to_string()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(ApiError::InvalidUrl(
                "Only HTTP and HTTPS server URLs are supported.".to_owned(),
            ));
        }
        if parsed.query().is_some() || parsed.fragment().is_some() {
            return Err(ApiError::InvalidUrl(
                "The server URL cannot contain a query or fragment.".to_owned(),
            ));
        }
        Ok(Self {
            http: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .map_err(|error| ApiError::Request(error.to_string()))?,
            base_url: trimmed.trim_end_matches('/').to_owned(),
            bearer_token: (!bearer_token.trim().is_empty()).then(|| bearer_token.trim().to_owned()),
            client_id: raep_types::FrameId::generate().to_string(),
        })
    }

    /// Shares the process identity used by the event-stream client.
    #[must_use]
    pub fn with_client_id(mut self, client_id: impl Into<String>) -> Self {
        self.client_id = client_id.into();
        self
    }

    /// The bearer token, for a caller that opens its own stream.
    #[must_use]
    pub fn bearer_token(&self) -> Option<&str> {
        self.bearer_token.as_deref()
    }

    /// The absolute URL of an endpoint.
    #[must_use]
    pub fn url(&self, endpoint: &Endpoint<'_>) -> String {
        format!("{}{}", self.base_url, endpoint.path())
    }

    /// Executes an endpoint and decodes its answer.
    ///
    /// # Errors
    ///
    /// Returns the transport error, a non-success status, or a body that does
    /// not match `T`.
    pub async fn execute<T: DeserializeOwned>(
        &self,
        endpoint: Endpoint<'_>,
    ) -> Result<T, ApiError> {
        let response = self.send(&endpoint, None).await?;
        decode(response).await
    }

    /// Executes an endpoint whose answer has no body.
    ///
    /// # Errors
    ///
    /// Returns the transport error or a non-success status.
    pub async fn execute_empty(&self, endpoint: Endpoint<'_>) -> Result<(), ApiError> {
        let response = self.send(&endpoint, None).await?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(status_error(response).await)
        }
    }

    /// Sends one frame to a session's command endpoint.
    ///
    /// # Errors
    ///
    /// Returns the transport error, a non-success status, or a rejected frame.
    pub async fn post_frame<P: Serialize>(
        &self,
        session: &str,
        kind: FrameType,
        payload: &P,
    ) -> Result<CommandResponse, ApiError> {
        let payload = serde_json::to_value(payload)
            .map_err(|error| ApiError::InvalidResponse(error.to_string()))?;
        let mut frame = Envelope::new(kind, payload, now_millis()?);
        frame.session_id = session.to_owned();
        self.post_command(session, &frame).await
    }

    /// Sends one frame to the default agent's command endpoint.
    ///
    /// # Errors
    ///
    /// Returns the transport error or a non-success status.
    pub async fn post_agent_frame<P: Serialize>(
        &self,
        kind: FrameType,
        payload: &P,
    ) -> Result<CommandResponse, ApiError> {
        let payload = serde_json::to_value(payload)
            .map_err(|error| ApiError::InvalidResponse(error.to_string()))?;
        let frame = Envelope::new(kind, payload, now_millis()?);
        self.post_frame_at(Endpoint::Commands, &frame, None).await
    }

    /// Sends a fully built frame to a session's command endpoint.
    ///
    /// # Errors
    ///
    /// Returns the transport error or a non-success status.
    pub async fn post_command(
        &self,
        session: &str,
        frame: &Envelope<Value>,
    ) -> Result<CommandResponse, ApiError> {
        self.post_frame_at(Endpoint::SessionCommands { id: session }, frame, None)
            .await
    }

    pub(super) async fn post_frame_at(
        &self,
        endpoint: Endpoint<'_>,
        frame: &Envelope<Value>,
        timeout: Option<std::time::Duration>,
    ) -> Result<CommandResponse, ApiError> {
        let body = serde_json::to_value(frame)
            .map_err(|error| ApiError::InvalidResponse(error.to_string()))?;
        let response = self
            .send_with_timeout(&endpoint, Some(body), timeout)
            .await?;
        decode(response).await
    }

    /// Sends a Norte Code command, typed, and reports the rejection message.
    ///
    /// # Errors
    ///
    /// Returns the transport error or the reason the host rejected it.
    pub async fn command(
        &self,
        session: Option<&str>,
        kind: ClientRequestKind,
    ) -> Result<CommandResponse, ApiError> {
        let timeout = matches!(
            &kind,
            ClientRequestKind::InstallPlugin { .. } | ClientRequestKind::UpdatePlugins { .. }
        )
        .then_some(std::time::Duration::from_secs(1800));
        let request = ClientRequest {
            request_id: u64::try_from(now_millis()?)
                .map_err(|error| ApiError::InvalidResponse(error.to_string()))?,
            kind,
        };
        let kind = FrameType::Extension("norte_code.command".to_owned());
        let payload = serde_json::to_value(request)
            .map_err(|error| ApiError::InvalidResponse(error.to_string()))?;
        let mut frame = Envelope::new(kind, payload, now_millis()?);
        let endpoint = match session {
            Some(session) => {
                frame.session_id = session.to_owned();
                Endpoint::SessionCommands { id: session }
            }
            // Catalogue writes, plugins, skills and MCP belong to the agent,
            // and the host serves them without inventing a session id.
            None => Endpoint::Commands,
        };
        let response = self
            .post_frame_at(endpoint, &frame, timeout)
            .await
            .map_err(|error| match error {
                ApiError::InvalidResponse(message) => ApiError::InvalidResponse(message),
                other => other,
            })?;
        if response.accepted {
            Ok(response)
        } else {
            Err(ApiError::InvalidResponse(response.error_message()))
        }
    }

    /// Uploads bytes into a session.
    ///
    /// # Errors
    ///
    /// Returns the transport error or a non-success status.
    pub async fn upload(
        &self,
        session: &str,
        mime_type: &str,
        bytes: Vec<u8>,
    ) -> Result<norte_code_wire::UploadReceipt, ApiError> {
        self.upload_with_options(
            session,
            mime_type,
            bytes,
            &norte_code_wire::UploadOptions::default(),
        )
        .await
    }

    /// Uploads one attachment with its display metadata.
    ///
    /// # Errors
    ///
    /// Returns the transport error or a non-success status.
    pub async fn upload_with_options(
        &self,
        session: &str,
        mime_type: &str,
        bytes: Vec<u8>,
        options: &norte_code_wire::UploadOptions,
    ) -> Result<norte_code_wire::UploadReceipt, ApiError> {
        let request = self
            .http
            .post(self.url(&Endpoint::SessionUpload { id: session }))
            .query(options)
            .header(reqwest::header::CONTENT_TYPE, mime_type)
            .body(bytes);
        let response = self
            .authorized(request)
            .send()
            .await
            .map_err(|error| request_error(&error))?;
        decode(response).await
    }

    /// Lists the artifacts attached to a session.
    ///
    /// # Errors
    ///
    /// Returns the transport error or a non-success status.
    pub async fn session_artifacts(
        &self,
        session: &str,
    ) -> Result<Vec<norte_code_wire::SessionArtifact>, ApiError> {
        self.execute(Endpoint::SessionArtifacts { id: session })
            .await
    }

    /// Downloads the stored bytes of an artifact.
    ///
    /// # Errors
    ///
    /// Returns the transport error or a non-success status.
    pub async fn download_session_artifact(
        &self,
        session: &str,
        id: &norte_code_wire::ArtifactId,
    ) -> Result<Vec<u8>, ApiError> {
        let response = self
            .send(&Endpoint::SessionArtifact { session, id }, None)
            .await?;
        if !response.status().is_success() {
            return Err(status_error(response).await);
        }
        bounded_bytes(response, MAX_DOWNLOAD_BYTES).await
    }

    /// The absolute URL of a session's event stream.
    #[must_use]
    ///
    /// # Errors
    ///
    /// Returns [`ApiError::InvalidUrl`] when the client has no base URL, which
    /// construction prevents.
    pub fn events_url(&self, session: &str, agent: Option<&str>) -> String {
        self.url(&Endpoint::SessionEvents(SessionEventsRequest {
            session,
            agent,
        }))
    }

    async fn send(
        &self,
        endpoint: &Endpoint<'_>,
        body: Option<Value>,
    ) -> Result<reqwest::Response, ApiError> {
        self.send_with_timeout(endpoint, body, None).await
    }

    async fn send_with_timeout(
        &self,
        endpoint: &Endpoint<'_>,
        body: Option<Value>,
        timeout: Option<std::time::Duration>,
    ) -> Result<reqwest::Response, ApiError> {
        let mut request = self.http.request(endpoint.method(), self.url(endpoint));
        if let Some(timeout) = timeout {
            request = request.timeout(timeout);
        }
        let body = match (body, endpoint.body()?) {
            (Some(body), _) | (None, Some(body)) => Some(body),
            (None, None) => None,
        };
        if let Some(body) = body {
            request = request.json(&body);
        }
        self.authorized(request)
            .send()
            .await
            .map_err(|error| request_error(&error))
    }

    fn authorized(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let request = match &self.bearer_token {
            Some(token) => request.bearer_auth(token),
            None => request,
        };
        request.header("x-norte-client-id", &self.client_id)
    }
}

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
const MAX_DOWNLOAD_BYTES: usize = 64 * 1024 * 1024;

fn request_error(error: &reqwest::Error) -> ApiError {
    ApiError::Request(error.to_string())
}

async fn decode<T: DeserializeOwned>(response: reqwest::Response) -> Result<T, ApiError> {
    let status = response.status();
    if !status.is_success() {
        return Err(status_error(response).await);
    }
    response
        .json::<T>()
        .await
        .map_err(|error| ApiError::InvalidResponse(error.to_string()))
}

pub(super) async fn status_error(response: reqwest::Response) -> ApiError {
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
async fn bounded_bytes(response: reqwest::Response, limit: usize) -> Result<Vec<u8>, ApiError> {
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

//! Axum bindings for the Norte Code RAEP host.

use axum::{
    Json, Router,
    body::Bytes,
    extract::{
        Path, Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use raep_types::{Envelope, FrameId, FrameType, StandardFrameType};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use std::sync::Arc;
use tower_http::{
    cors::{AllowOrigin, Any, CorsLayer},
    limit::RequestBodyLimitLayer,
    timeout::RequestBodyTimeoutLayer,
    trace::TraceLayer,
};

use crate::payloads::payload;
use crate::{HostError, NorteCodeRaepHost};

mod artifacts;
mod commands;
mod events;
mod plugin_widgets;
mod resources;
mod seen_frames;
mod websocket;

use artifacts::{
    commit_import, delete_import, download_artifact, download_export, download_session_artifact,
    download_session_output, import_bundle, list_session_artifacts, upload_artifact,
    upload_session_upload,
};
use commands::{agent_commands, commands};
use resources::{
    agent_versions, clear_data, create_session, delete_session, list_agents, list_child_sessions,
    list_sessions, patch_session, read_agent, read_session,
};
use websocket::websocket;

/// A health/live payload.
#[derive(Debug, serde::Serialize)]
struct LivePayload {
    status: &'static str,
}

/// An error body shared by every rejected HTTP response.
#[derive(Debug, serde::Serialize)]
struct ErrorBody {
    code: &'static str,
    message: String,
}

/// A rejected-response payload.
#[derive(Debug, serde::Serialize)]
struct RejectedPayload {
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    accepted: Option<bool>,
    error: ErrorBody,
}

/// A telemetry failure payload.
#[derive(Debug, serde::Serialize)]
struct TelemetryFailedPayload {
    status: &'static str,
    error: ErrorBody,
}

/// An agent list payload.
#[derive(Debug, serde::Serialize)]
struct AgentListPayload {
    agents: Vec<Value>,
    next_cursor: Option<String>,
}

// The child list is the shared shape, not a second struct with the same fields.
use norte_code_wire::ChildSessionSummary as ChildSessionPayload;
use norte_code_wire::SessionListPayload;

#[derive(Debug, serde::Serialize)]
struct ChildSessionListPayload {
    children: Vec<ChildSessionPayload>,
}

/// An artifact reference payload.
#[derive(Debug, serde::Serialize)]
struct ArtifactRefPayload<'a> {
    id: &'a str,
    mime_type: &'a str,
    bytes: u64,
}

/// A command response payload.
#[derive(Debug, serde::Serialize)]
struct CommandResponsePayload {
    accepted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    events: Option<Vec<Envelope<Value>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<ErrorBody>,
}

/// Builds the RAEP HTTP, WebSocket and SSE routes for a host.
pub fn router(host: Arc<NorteCodeRaepHost>) -> Router {
    let limits = HostConfigLimits::from_host(&host);
    let cors_host = Arc::clone(&host);
    Router::new()
        .route("/raep/v1/ws", get(websocket))
        .route("/raep/v1/info", get(info))
        .route("/raep/v1/telemetry", get(telemetry))
        .route("/raep/v1/telemetry/overview", get(telemetry_overview))
        .route(
            "/raep/v1/artifacts",
            post(upload_artifact).layer(RequestBodyLimitLayer::new(limits.max_artifact_bytes)),
        )
        .route(
            "/raep/v1/sessions/{session_id}/uploads",
            post(upload_session_upload)
                .layer(RequestBodyLimitLayer::new(limits.max_artifact_bytes)),
        )
        .route("/raep/v1/artifacts/{artifact_id}", get(download_artifact))
        .route(
            "/raep/v1/sessions/{session_id}/artifacts",
            get(list_session_artifacts),
        )
        .route(
            "/raep/v1/sessions/{session_id}/artifacts/{artifact_id}",
            get(download_session_artifact),
        )
        .route("/raep/v1/exports/{export_id}", get(download_export))
        .route(
            "/raep/v1/imports",
            post(import_bundle).layer(RequestBodyLimitLayer::new(limits.max_export_bytes)),
        )
        .route(
            "/raep/v1/imports/{import_id}/commit",
            post(commit_import).layer(RequestBodyLimitLayer::new(limits.max_frame_bytes)),
        )
        .route(
            "/raep/v1/imports/{import_id}",
            axum::routing::delete(delete_import),
        )
        .route("/raep/v1/health/live", get(health_live))
        .route("/raep/v1/health/ready", get(health_ready))
        .route("/raep/v1/agents", get(list_agents))
        .route("/raep/v1/data", axum::routing::delete(clear_data))
        .route("/raep/v1/agents/{agent_id}", get(read_agent))
        .route("/raep/v1/agents/{agent_id}/versions", get(agent_versions))
        .route(
            "/raep/v1/sessions",
            get(list_sessions)
                .post(create_session)
                .layer(RequestBodyLimitLayer::new(limits.max_frame_bytes)),
        )
        .route(
            "/raep/v1/sessions/{session_id}",
            get(read_session)
                .patch(patch_session)
                .delete(delete_session)
                .layer(RequestBodyLimitLayer::new(limits.max_frame_bytes)),
        )
        .route(
            "/raep/v1/sessions/{session_id}/children",
            get(list_child_sessions),
        )
        .route("/raep/v1/sessions/{session_id}/events", get(events::events))
        .route(
            "/raep/v1/sessions/{session_id}/outputs/{output_id}",
            get(download_session_output),
        )
        .route(
            "/raep/v1/sessions/{session_id}/commands",
            post(commands).layer(RequestBodyLimitLayer::new(limits.max_frame_bytes)),
        )
        .route(
            "/raep/v1/commands",
            post(agent_commands).layer(RequestBodyLimitLayer::new(limits.max_frame_bytes)),
        )
        .route(
            "/raep/v1/plugin-widgets",
            post(plugin_widgets::read).layer(RequestBodyLimitLayer::new(limits.max_frame_bytes)),
        )
        .route("/raep/v1/quota", get(quota))
        .layer(RequestBodyTimeoutLayer::new(limits.command_timeout))
        .layer(TraceLayer::new_for_http())
        .layer(
            CorsLayer::new()
                .allow_origin(AllowOrigin::predicate(move |origin, _| {
                    origin
                        .to_str()
                        .is_ok_and(|origin| cors_host.origin_allowed(origin))
                }))
                .allow_methods(Any)
                .allow_headers(Any),
        )
        .with_state(host)
}

struct HostConfigLimits {
    max_frame_bytes: usize,
    max_artifact_bytes: usize,
    max_export_bytes: usize,
    command_timeout: std::time::Duration,
}

impl HostConfigLimits {
    fn from_host(host: &NorteCodeRaepHost) -> Self {
        let info = host.info();
        Self {
            max_frame_bytes: info["limits"]["max_frame_bytes"]
                .as_u64()
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(1024 * 1024),
            max_artifact_bytes: host.max_artifact_bytes(),
            max_export_bytes: host.max_export_bytes(),
            command_timeout: host.command_timeout(),
        }
    }
}

async fn info(State(host): State<Arc<NorteCodeRaepHost>>, headers: HeaderMap) -> Response {
    if let Err(response) = origin_guard(&host, &headers) {
        return response;
    }
    Json(host.info()).into_response()
}

async fn health_live() -> Json<Value> {
    Json(payload(LivePayload { status: "live" }))
}

async fn health_ready(State(host): State<Arc<NorteCodeRaepHost>>) -> Json<Value> {
    Json(host.readiness())
}

async fn quota(State(host): State<Arc<NorteCodeRaepHost>>, headers: HeaderMap) -> Response {
    let principal = match principal(&host, &headers) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    Json(host.quota(&principal).await).into_response()
}

struct TelemetryQuery {
    /// `column=value`, repeatable; see `Match::parse` for the value forms.
    filter: Vec<String>,
    /// `column` or `-column`, repeatable.
    order: Vec<String>,
    /// Rows to return; no ceiling.
    limit: Option<u64>,
    /// Rows to skip.
    offset: Option<u64>,
}

impl TelemetryQuery {
    /// Reads the query string, keeping every repeated key.
    ///
    /// A form decoder rather than axum's `Query`, which deserializes a
    /// repeated key into a sequence the URL cannot express.
    fn parse(raw: Option<&str>) -> Result<Self, String> {
        let mut query = Self {
            filter: Vec::new(),
            order: Vec::new(),
            limit: None,
            offset: None,
        };
        for (key, value) in crate::query::pairs(raw.unwrap_or_default()) {
            match key.as_ref() {
                "filter" => query.filter.push(value),
                "order" => query.order.push(value),
                "limit" => {
                    query.limit = Some(
                        value
                            .parse()
                            .map_err(|_| format!("limit `{value}` is not a number"))?,
                    );
                }
                "offset" => {
                    query.offset = Some(
                        value
                            .parse()
                            .map_err(|_| format!("offset `{value}` is not a number"))?,
                    );
                }
                other => return Err(format!("unknown query parameter `{other}`")),
            }
        }
        Ok(query)
    }
}

#[derive(serde::Deserialize)]
struct OverviewQuery {
    window: Option<String>,
    recent: Option<usize>,
}

impl TelemetryQuery {
    /// Reads the query string into the request ledger query.
    ///
    /// A filter is `column=value`; a column that is not one of the ledger's is
    /// refused with the ones that exist, so a typo does not read as no results.
    fn into_request(self) -> Result<norte_code_wire::request_query::RequestQuery, Response> {
        let mut filters = Vec::new();
        for word in self.filter {
            let Some((column, value)) = split_filter(&word) else {
                return Err(invalid(&format!(
                    "`{word}` is not `column=value`; the columns are in `norte service telemetry --help`"
                )));
            };
            let column = column.parse().map_err(
                |error: norte_code_wire::request_query::UnknownColumn| invalid(&error.to_string()),
            )?;
            filters.push(norte_code_wire::request_query::Filter {
                column,
                match_: norte_code_wire::request_query::Match::parse(value),
            });
        }
        let request = norte_code_wire::request_query::RequestQuery {
            filters,
            order: self
                .order
                .iter()
                .map(|word| norte_code_wire::request_query::Order::parse(word))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| invalid(&error.to_string()))?,
            limit: self.limit,
            offset: self.offset,
        };
        Ok(request)
    }
}

/// Splits one filter word into its column and its value.
///
/// The value may start with `>=` or `<=`, so the separator is the first `=`
/// that is not part of one of those: `duration_ms>=60000` is the column
/// `duration_ms` and the value `>=60000`.
fn split_filter(word: &str) -> Option<(&str, &str)> {
    let at = word.find('=')?;
    // The `=` of `>=` or `<=` belongs to the operator, which is part of the
    // value, so the column ends before it.
    match word.as_bytes().get(at.wrapping_sub(1)) {
        Some(b'>' | b'<') => Some((&word[..at - 1], &word[at - 1..])),
        _ => Some((&word[..at], &word[at + 1..])),
    }
}

async fn telemetry_overview(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
    Query(query): Query<OverviewQuery>,
) -> Response {
    let principal = match principal(&host, &headers) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    let window =
        norte_code_wire::TelemetryWindow::parse(query.window.as_deref().unwrap_or_default());
    match host
        .telemetry_overview(window, query.recent, &principal)
        .await
    {
        Ok(overview) => Json(overview).into_response(),
        Err(error) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(payload(TelemetryFailedPayload {
                status: "error",
                error: ErrorBody {
                    code: "TELEMETRY_FAILED",
                    message: error.to_string(),
                },
            })),
        )
            .into_response(),
    }
}

async fn telemetry(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Response {
    let principal = match principal(&host, &headers) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    let query = match TelemetryQuery::parse(uri.query()) {
        Ok(query) => query,
        Err(message) => return invalid(&message),
    };
    let request = match query.into_request() {
        Ok(request) => request,
        Err(response) => return response,
    };
    match host.telemetry_report(&request, &principal).await {
        Ok(report) => Json(report).into_response(),
        Err(error) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(payload(TelemetryFailedPayload {
                status: "error",
                error: ErrorBody {
                    code: "TELEMETRY_FAILED",
                    message: error.to_string(),
                },
            })),
        )
            .into_response(),
    }
}

fn not_found_message(message: &str) -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(payload(RejectedPayload {
            status: "error",
            accepted: Some(false),
            error: ErrorBody {
                code: "NOT_FOUND",
                message: message.to_owned(),
            },
        })),
    )
        .into_response()
}

fn not_found() -> Response {
    not_found_message("session not found")
}

/// The answer to an authenticated request for something it may not do.
fn forbidden(message: &str) -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(payload(RejectedPayload {
            status: "error",
            accepted: Some(false),
            error: ErrorBody {
                code: "FORBIDDEN",
                message: message.to_owned(),
            },
        })),
    )
        .into_response()
}

fn invalid(message: &str) -> Response {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(payload(RejectedPayload {
            status: "error",
            accepted: Some(false),
            error: ErrorBody {
                code: "INVALID_FRAME",
                message: message.to_owned(),
            },
        })),
    )
        .into_response()
}

fn error_frame(error: &HostError) -> Envelope<Value> {
    correlated_error_frame(error, None, String::new())
}

fn correlated_error_frame(
    error: &HostError,
    reference: Option<FrameId>,
    session_id: String,
) -> Envelope<Value> {
    let code = error_code(error);
    let retryable = matches!(
        error,
        HostError::SessionBusy | HostError::Busy(_) | HostError::TurnNotActive
    );
    let mut frame = Envelope::new(
        FrameType::Standard(StandardFrameType::Error),
        payload(raep_types::ErrorPayload {
            code: code.to_owned(),
            message: error.to_string(),
            retryable: Some(retryable),
            details: None,
        }),
        0,
    );
    frame.reference = reference;
    frame.session_id = session_id;
    frame
}

fn error_code(error: &HostError) -> &'static str {
    match error {
        HostError::UnknownType(_) => "UNKNOWN_TYPE",
        HostError::IdempotencyConflict(_) => "IDEMPOTENCY_CONFLICT",
        HostError::SessionBusy | HostError::Busy(_) => "SESSION_BUSY",
        HostError::TurnNotActive => "TURN_NOT_ACTIVE",
        HostError::JobNotFound => "JOB_NOT_FOUND",
        HostError::JobNotRunning => "JOB_NOT_RUNNING",
        HostError::JobOutputExpired => "JOB_OUTPUT_EXPIRED",
        HostError::ImportNotFound => "IMPORT_NOT_FOUND",
        HostError::SessionNotFound => "SESSION_NOT_FOUND",
        HostError::UnsupportedVersion => "UNSUPPORTED_VERSION",
        HostError::InvalidFrame(_) => "INVALID_FRAME",
        HostError::Service(_) => "UNAVAILABLE",
        HostError::Replay(_) | HostError::ReplayJournal(_) => "REPLAY_TRUNCATED",
        HostError::Serialization(_) | HostError::Artifact(_) | HostError::Upload(_) => "INTERNAL",
    }
}

fn error_status(error: &HostError) -> StatusCode {
    match error {
        HostError::UnknownType(_) => StatusCode::BAD_REQUEST,
        HostError::IdempotencyConflict(_)
        | HostError::SessionBusy
        | HostError::TurnNotActive
        | HostError::Busy(_) => StatusCode::CONFLICT,
        HostError::UnsupportedVersion => StatusCode::UPGRADE_REQUIRED,
        HostError::SessionNotFound | HostError::ImportNotFound | HostError::JobNotFound => {
            StatusCode::NOT_FOUND
        }
        HostError::Service(_) => StatusCode::SERVICE_UNAVAILABLE,
        HostError::Serialization(_) | HostError::Artifact(_) | HostError::Upload(_) => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
        HostError::InvalidFrame(_)
        | HostError::Replay(_)
        | HostError::ReplayJournal(_)
        | HostError::JobNotRunning
        | HostError::JobOutputExpired => StatusCode::UNPROCESSABLE_ENTITY,
    }
}

#[allow(clippy::result_large_err)]
fn origin_guard(host: &NorteCodeRaepHost, headers: &HeaderMap) -> Result<(), Response> {
    if let Some(origin) = headers.get("origin").and_then(|value| value.to_str().ok())
        && !host.origin_allowed(origin)
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(payload(RejectedPayload {
                status: "error",
                accepted: Some(false),
                error: ErrorBody {
                    code: "ORIGIN_NOT_ALLOWED",
                    message: "origin is not allowed".to_owned(),
                },
            })),
        )
            .into_response());
    }
    Ok(())
}

#[allow(clippy::result_large_err)]
fn principal(host: &NorteCodeRaepHost, headers: &HeaderMap) -> Result<String, Response> {
    origin_guard(host, headers)?;
    if !host.authentication_enabled() {
        return Ok(host.anonymous_principal().to_owned());
    }
    let supplied = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    supplied
        .and_then(|token| host.authenticate_bearer(token))
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(payload(RejectedPayload {
                    status: "error",
                    accepted: Some(false),
                    error: ErrorBody {
                        code: "UNAUTHENTICATED",
                        message: "valid bearer token required".to_owned(),
                    },
                })),
            )
                .into_response()
        })
}

#[cfg(test)]
#[path = "../tests/flows/http.rs"]
mod tests;

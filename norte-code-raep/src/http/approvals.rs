//! Direct reply only. Raw review arguments and capability headers must never
//! enter the session event bus, replay journal or command/idempotency cache.
use super::{
    Arc, HeaderMap, HeaderValue, IntoResponse, Json, NorteCodeRaepHost, Path, Response, State,
    StatusCode, principal,
};
use super::{RequestBodyLimitLayer, Router, get, post, summary_review};
use norte_code_wire::approval::{CONTROLLER_HEADER, Decision};
use uuid::Uuid;

pub(super) fn routes() -> Router<Arc<NorteCodeRaepHost>> {
    Router::new()
        .route(
            "/raep/v1/sessions/{session_id}/summary-review",
            post(summary_review::offer).layer(RequestBodyLimitLayer::new(1024)),
        )
        .route(
            "/raep/v1/sessions/{session_id}/summary-review/confirm",
            post(summary_review::confirm).layer(RequestBodyLimitLayer::new(256)),
        )
        .route("/raep/v1/sessions/{session_id}/approvals", get(pending))
        .route(
            "/raep/v1/sessions/{session_id}/approvals/{id}",
            post(resolve).layer(RequestBodyLimitLayer::new(1024)),
        )
}

pub(super) fn controller(
    host: &NorteCodeRaepHost,
    headers: &HeaderMap,
) -> Result<(String, Uuid), Response> {
    let owner = principal(host, headers)?;
    if !host.authentication_enabled() {
        return Err(StatusCode::FORBIDDEN.into_response());
    }
    let secret = headers
        .get(CONTROLLER_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| Uuid::parse_str(v).ok())
        .ok_or_else(|| StatusCode::FORBIDDEN.into_response())?;
    Ok((owner, secret))
}
pub(super) async fn pending(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
    Path(session): Path<String>,
) -> Response {
    let (owner, secret) = match controller(&host, &headers) {
        Ok(proof) => proof,
        Err(r) => return r,
    };
    let mut response = match host.review_approvals(&session, &owner, secret) {
        Ok(p) => Json(p).into_response(),
        Err(_) => StatusCode::FORBIDDEN.into_response(),
    };
    response
        .headers_mut()
        .insert("cache-control", HeaderValue::from_static("no-store"));
    response
}
pub(super) async fn resolve(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
    Path((session, id)): Path<(String, Uuid)>,
    Json(decision): Json<Decision>,
) -> Response {
    let (owner, secret) = match controller(&host, &headers) {
        Ok(proof) => proof,
        Err(r) => return r,
    };
    match host.answer_approval(&session, &owner, secret, id, decision.allow) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(super::HostError::Forbidden) => StatusCode::FORBIDDEN.into_response(),
        Err(_) => StatusCode::CONFLICT.into_response(),
    }
}

//! Direct reply only. Raw review arguments and capability headers must never
//! enter the session event bus, replay journal or command/idempotency cache.
use super::{
    Arc, HeaderMap, HeaderValue, IntoResponse, Json, NorteCodeRaepHost, Path, Response, State,
    StatusCode, principal,
};
use norte_code_wire::approval::{CONTROLLER_HEADER, Decision};
use uuid::Uuid;

fn controller(host: &NorteCodeRaepHost, headers: &HeaderMap) -> Result<(String, Uuid), Response> {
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

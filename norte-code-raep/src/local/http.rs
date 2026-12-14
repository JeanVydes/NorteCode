//! Deployment gate only. RAEP still authenticates and authorizes each request.
use axum::{
    Router,
    extract::{MatchedPath, Request, State},
    http::{Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use std::{net::SocketAddr, sync::Arc};

pub(super) fn restrict(app: Router, address: SocketAddr) -> Router {
    let authority: Arc<str> = address.to_string().into();
    app.layer(middleware::from_fn_with_state(authority, gate))
}

async fn gate(State(authority): State<Arc<str>>, request: Request, next: Next) -> Response {
    let matched = request
        .extensions()
        .get::<MatchedPath>()
        .map(MatchedPath::as_str);
    if !matches!(
        (request.method(), matched),
        (
            &Method::GET,
            Some("/raep/v2/info" | "/raep/v2/sessions/{session_id}/events")
        ) | (&Method::POST, Some("/raep/v2/commands"))
            | (&Method::DELETE, Some("/raep/v2/connection"))
    ) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let headers = request.headers();
    if request.uri().authority().is_some()
        || request.uri().scheme().is_some()
        || headers.contains_key(header::ORIGIN)
        || headers.contains_key(header::UPGRADE)
        || headers.get_all(header::HOST).iter().count() != 1
        || headers
            .get(header::HOST)
            .map(axum::http::HeaderValue::as_bytes)
            != Some(authority.as_bytes())
        || headers.get_all(header::AUTHORIZATION).iter().count() > 1
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

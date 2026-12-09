//! Shared request origin and bearer authentication, before transport-specific authorization.
use super::{
    ErrorBody, HeaderMap, IntoResponse, Json, NorteCodeRaepHost, RejectedPayload, Response,
    StatusCode, payload,
};

#[allow(clippy::result_large_err)]
pub(super) fn origin_guard(host: &NorteCodeRaepHost, headers: &HeaderMap) -> Result<(), Response> {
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
pub(super) fn principal(host: &NorteCodeRaepHost, headers: &HeaderMap) -> Result<String, Response> {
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

//! Direct private request/response, with no frame cache, event journal, legacy command or SSE broadcast.
use super::{
    Arc, HeaderMap, HeaderValue, IntoResponse, Json, NorteCodeRaepHost, Path, Response, State,
    StatusCode, approvals::controller,
};
use serde::Deserialize;
use uuid::Uuid;

use crate::host::approval_channel::SummaryOffer;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Confirm {
    challenge: Uuid,
}

fn private(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert("cache-control", HeaderValue::from_static("no-store"));
    response
}

pub(super) async fn offer(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
    Path(session): Path<String>,
    Json(request): Json<SummaryOffer>,
) -> Response {
    let (owner, secret) = match controller(&host, &headers) {
        Ok(proof) => proof,
        Err(r) => return private(r),
    };
    private(
        match host
            .offer_summary_review(&session, &owner, secret, request)
            .await
        {
            Ok(review) => Json(review).into_response(),
            Err(_) => StatusCode::FORBIDDEN.into_response(),
        },
    )
}

pub(super) async fn confirm(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
    Path(session): Path<String>,
    Json(request): Json<Confirm>,
) -> Response {
    let (owner, secret) = match controller(&host, &headers) {
        Ok(proof) => proof,
        Err(r) => return private(r),
    };
    private(
        match host.confirm_summary_review(&session, &owner, secret, request.challenge) {
            Ok(receipt) => (StatusCode::ACCEPTED, Json(receipt)).into_response(),
            Err(_) => StatusCode::FORBIDDEN.into_response(),
        },
    )
}

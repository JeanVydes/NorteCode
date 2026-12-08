//! HTTP command admission and replies.

#[allow(clippy::wildcard_imports)]
use super::*;

use crate::host::{
    ServiceFailure, attachments::AttachmentLifetime, turn_admission::TurnAdmission,
    turn_handles::TurnKey,
};

pub(super) async fn commands(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(mut frame): Json<Envelope<Value>>,
) -> Response {
    if frame.kind != FrameType::Standard(StandardFrameType::Ack) {
        tracing::info!(session = %session_id, kind = ?frame.kind, request = %frame.id, "raep command received");
    }
    let principal = match principal(&host, &headers) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    if frame.session_id.is_empty() {
        frame.session_id = session_id;
    } else if frame.session_id != session_id {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(payload(RejectedPayload {
                status: "error",
                accepted: Some(false),
                error: ErrorBody {
                    code: "INVALID_FRAME",
                    message: "session_id does not match path".to_owned(),
                },
            })),
        )
            .into_response();
    }
    if let Some(client_id) = headers
        .get("x-norte-client-id")
        .and_then(|value| value.to_str().ok())
        .filter(|id| !id.is_empty() && id.len() <= 128)
    {
        crate::host::set_frame_client_id(&mut frame, client_id);
    }
    // The HTTP reply reports admission. The turn output belongs on the event stream.
    let starts_a_turn = match &frame.kind {
        FrameType::Standard(StandardFrameType::UserInput) => true,
        FrameType::Extension(name) if name == crate::NorteCodeExtension::Command.as_str() => {
            serde_json::from_value::<norte_code_wire::ClientRequest>(frame.payload.clone())
                .is_ok_and(|request| {
                    matches!(
                        request.kind,
                        norte_code_wire::ClientRequestKind::SendMessage { .. }
                    )
                })
        }
        _ => false,
    };
    if starts_a_turn {
        return start_http_turn(host, frame, principal).await;
    }
    let request_id = frame.id.clone();
    let request_session_id = frame.session_id.clone();
    let result = tokio::time::timeout(
        host.command_timeout(),
        host.handle_as(frame, Some(&principal)),
    )
    .await;
    command_reply(result, request_id, request_session_id)
}

async fn start_http_turn(
    host: Arc<NorteCodeRaepHost>,
    frame: Envelope<Value>,
    principal: String,
) -> Response {
    let request_id = frame.id.clone();
    let session = frame.session_id.clone();
    let key = TurnKey::new(session.clone(), request_id.clone());
    let cleanup_key = key.clone();
    let (reply, admission) = tokio::sync::oneshot::channel();
    let (start, registered) = tokio::sync::oneshot::channel();
    let handle = tokio::spawn({
        let host = Arc::clone(&host);
        async move {
            // The task must be registered before it can finish and remove itself.
            if registered.await.is_ok() {
                run_http_turn(&host, frame, &principal, TurnAdmission::new(reply)).await;
                host.finish_tracked_turn(&cleanup_key);
            }
        }
    });
    host.track_turn(key, handle);
    let _ = start.send(());
    let result = tokio::time::timeout(host.command_timeout(), admission)
        .await
        .map(|reply| {
            reply.unwrap_or_else(|_| {
                Err(HostError::Service(ServiceFailure::message(
                    "turn task stopped",
                )))
            })
        });
    command_reply(result, request_id, session)
}

async fn run_http_turn(
    host: &NorteCodeRaepHost,
    frame: Envelope<Value>,
    principal: &str,
    mut admission: TurnAdmission,
) {
    let session = frame.session_id.clone();
    let request = frame.id.clone();
    let turn = frame.turn_id.clone();
    let outcome = host
        .dispatch(
            frame,
            Some(principal),
            AttachmentLifetime::Standalone,
            &mut admission,
        )
        .await;
    if let Err(error) = &outcome {
        tracing::warn!(%session, %request, %error, "raep turn command failed");
    }
    if let Err(error) = admission.finish(outcome) {
        let mut frame = correlated_error_frame(&error, Some(request), session.clone());
        frame.turn_id = turn;
        if let Err(error) = host.emit_frame(&session, frame).await {
            tracing::warn!(%session, %error, "could not publish RAEP turn error");
        }
    }
}

/// Handles a command that is not scoped to a session.
///
/// Catalogue writes, plugin operations, skills and MCP listing belong to the
/// agent, and a client used to reach them through a placeholder session id
/// that existed nowhere. This route takes the frame as it is: a kind that does
/// need a session answers with the service's own error.
pub(super) async fn agent_commands(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
    Json(frame): Json<Envelope<Value>>,
) -> Response {
    let principal = match principal(&host, &headers) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    let request_id = frame.id.clone();
    let request_session_id = frame.session_id.clone();
    let result = tokio::time::timeout(
        host.command_timeout(),
        host.handle_as(frame, Some(&principal)),
    )
    .await;
    command_reply(result, request_id, request_session_id)
}

fn command_reply(
    result: Result<Result<Vec<Envelope<Value>>, HostError>, tokio::time::error::Elapsed>,
    request_id: raep_types::FrameId,
    request_session_id: String,
) -> Response {
    match result {
        Ok(Ok(events)) => (
            StatusCode::ACCEPTED,
            Json(payload(CommandResponsePayload {
                accepted: true,
                events: Some(events),
                error: None,
            })),
        )
            .into_response(),
        Err(_) => {
            let error = HostError::Service(ServiceFailure::message("command timed out"));
            (
                StatusCode::REQUEST_TIMEOUT,
                Json(correlated_error_frame(
                    &error,
                    Some(request_id),
                    request_session_id,
                )),
            )
                .into_response()
        }
        Ok(Err(error)) => {
            let status = error_status(&error);
            (
                status,
                Json(correlated_error_frame(
                    &error,
                    Some(request_id),
                    request_session_id,
                )),
            )
                .into_response()
        }
    }
}

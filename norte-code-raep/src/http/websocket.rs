//! HTTP handlers for the RAEP websocket.

#[allow(clippy::wildcard_imports)]
use super::*;
use crate::host::ServiceFailure;
mod routes;
use routes::Routes;

pub(super) async fn websocket(
    State(host): State<Arc<NorteCodeRaepHost>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let supports_raep_v1 = headers
        .get("sec-websocket-protocol")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(',')
                .any(|protocol| protocol.trim() == "raep.v1")
        });
    if !supports_raep_v1 {
        return StatusCode::UPGRADE_REQUIRED.into_response();
    }
    let principal = match principal(&host, &headers) {
        Ok(principal) => principal,
        Err(response) => return response,
    };
    let Some(permit) = host.try_connection() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    upgrade
        .protocols(["raep.v1"])
        .max_message_size(host.max_frame_bytes())
        .on_upgrade(move |socket| websocket_session(host, socket, permit, principal))
        .into_response()
}

#[allow(clippy::too_many_lines)]
async fn websocket_session(
    host: Arc<NorteCodeRaepHost>,
    mut socket: WebSocket,
    _permit: tokio::sync::OwnedSemaphorePermit,
    principal: String,
) {
    if send_frame(&mut socket, host.hello()).await.is_err() {
        return;
    }
    let mut routes = Routes::new(host.clone());
    let mut heartbeat = tokio::time::interval(std::time::Duration::from_secs(20));
    heartbeat.tick().await; // Consume the immediate tick; HELLO was just sent.
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_pong = tokio::time::Instant::now();

    'connection: loop {
        tokio::select! {
            message = socket.recv() => {
                let Some(Ok(message)) = message else { break };
                match message {
            Message::Text(text) => {
                if text.len() > host.max_frame_bytes() {
                    close_socket(&mut socket, 1009, "RAEP frame exceeds size limit").await;
                    break 'connection;
                }
                let Ok(frame) = serde_json::from_str::<Envelope<Value>>(&text) else {
                    close_socket(&mut socket, 4400, "malformed RAEP JSON frame").await;
                    break 'connection;
                };
                if frame.version != raep_types::WIRE_VERSION {
                    close_socket(&mut socket, 4426, "unsupported RAEP wire version").await;
                    break 'connection;
                }
                if !Box::pin(process_command(&host, &mut routes, &mut socket, &principal, frame)).await {
                    break 'connection;
                }
            }
            Message::Ping(payload) => {
                if socket.send(Message::Pong(payload)).await.is_err() {
                    break 'connection;
                }
            }
            Message::Pong(_) => last_pong = tokio::time::Instant::now(),
            Message::Binary(_) => {
                close_socket(&mut socket, 4400, "RAEP requires text JSON frames").await;
                break 'connection;
            }
            Message::Close(_) => break 'connection,
                }
            }
            frame = routes.next() => {
                if send_frame(&mut socket, frame).await.is_err() { break; }
            }
            _ = heartbeat.tick() => {
                if last_pong.elapsed() >= std::time::Duration::from_secs(60) {
                    close_socket(&mut socket, 1001, "websocket heartbeat timed out").await;
                    break 'connection;
                }
                if socket.send(Message::Ping(axum::body::Bytes::new())).await.is_err() {
                    break 'connection;
                }
            }
        }
    }
}

async fn process_command(
    host: &NorteCodeRaepHost,
    routes: &mut Routes,
    socket: &mut WebSocket,
    principal: &str,
    frame: Envelope<Value>,
) -> bool {
    let session = frame.session_id.clone();
    let request = frame.id.clone();
    let attach = frame.kind == FrameType::Standard(StandardFrameType::SessionAttach);
    let detach = frame.kind == FrameType::Standard(StandardFrameType::SessionDetach);
    let close = frame.kind == FrameType::Standard(StandardFrameType::SessionClose);
    let lease = routes.lease(&session);
    let retry = attach && routes.retry(&request);
    let room = routes.has_room(&session);
    let execute = async {
        if attach && !retry {
            if !room {
                return Err(HostError::Busy(
                    "websocket subscription limit reached".into(),
                ));
            }
            let (frames, live) = host.open_event_stream(frame, principal).await?;
            Ok((frames, Some(live)))
        } else {
            let frames = if detach {
                host.handle_stream_detach(
                    frame,
                    principal,
                    lease.as_ref().ok_or(HostError::Forbidden)?,
                )
                .await?
            } else {
                host.handle_stream(frame, principal).await?
            };
            Ok((frames, None))
        }
    };
    let future = tokio::time::timeout(host.command_timeout(), execute);
    tokio::pin!(future);
    let mut emitted = super::seen_frames::SeenFrames::from_initial(std::iter::empty());
    loop {
        tokio::select! {
            result = &mut future => {
                let outcome = result.unwrap_or_else(|_| Err(HostError::Service(ServiceFailure::message("command timed out"))));
                match outcome {
                    Ok((frames, live)) => {
                        if let Some(live) = live { routes.attach(live, request, &frames); }
                        if detach || close { routes.remove(&session); }
                        for f in frames {
                            routes.remember_response(&f);
                            if emitted.insert(f.id.clone()) && send_frame(socket, f).await.is_err() { return false; }
                        }
                        return true;
                    }
                    Err(error) => return send_frame(socket, correlated_error_frame(&error, Some(request),session)).await.is_ok(),
                }
            }
            live = routes.next() => {
                if emitted.insert(live.id.clone()) && send_frame(socket, live).await.is_err() { return false; }
            }
        }
    }
}

async fn close_socket(socket: &mut WebSocket, code: u16, reason: &'static str) {
    let _ = socket
        .send(Message::Close(Some(axum::extract::ws::CloseFrame {
            code,
            reason: reason.into(),
        })))
        .await;
}

async fn send_frame(socket: &mut WebSocket, frame: Envelope<Value>) -> Result<(), ()> {
    let text = serde_json::to_string(&frame).map_err(|_| ())?;
    socket
        .send(Message::Text(text.into()))
        .await
        .map_err(|_| ())
}

//! Real authenticated TCP upgrade, socket lifecycle, and bounded multi-session delivery.
use super::*;
use futures_util::{SinkExt as _, StreamExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{
    WebSocketStream, client_async,
    tungstenite::{Message as WsMessage, client::IntoClientRequest as _},
};

type Socket = WebSocketStream<TcpStream>;
type Frame = Envelope<Value>;

async fn socket(addr: std::net::SocketAddr) -> Socket {
    let mut req = format!("ws://{addr}/raep/v1/ws")
        .into_client_request()
        .expect("local WebSocket fixture");
    req.headers_mut().insert(
        "authorization",
        "Bearer fixture".parse().expect("local WebSocket fixture"),
    );
    req.headers_mut().insert(
        "sec-websocket-protocol",
        "raep.v1".parse().expect("local WebSocket fixture"),
    );
    let (mut ws, _) = client_async(
        req,
        TcpStream::connect(addr)
            .await
            .expect("local WebSocket fixture"),
    )
    .await
    .expect("local WebSocket fixture");
    until(&mut ws, |f| {
        f.kind == FrameType::Standard(StandardFrameType::Hello)
    })
    .await;
    ws
}

async fn until(ws: &mut Socket, check: impl Fn(&Frame) -> bool) -> Frame {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let msg = ws.next().await.expect("socket closed").expect("receive");
            if let WsMessage::Text(text) = msg {
                let frame = serde_json::from_str(&text).expect("RAEP frame");
                if check(&frame) {
                    return frame;
                }
            }
        }
    })
    .await
    .expect("frame deadline")
}

fn cmd(session: &str, kind: StandardFrameType, value: Value) -> Frame {
    let mut f = Envelope::new(FrameType::Standard(kind), value, 0);
    f.session_id = session.to_owned();
    crate::host::set_frame_client_id(&mut f, "same-label");
    f
}
async fn send(ws: &mut Socket, f: &Frame) {
    ws.send(WsMessage::Text(
        serde_json::to_string(f)
            .expect("local WebSocket fixture")
            .into(),
    ))
    .await
    .expect("local WebSocket fixture");
}
async fn attach(ws: &mut Socket, session: &str) -> (String, FrameId) {
    let f = cmd(
        session,
        StandardFrameType::SessionAttach,
        json!({"agent_id":"norte-code","mode":"observer"}),
    );
    send(ws, &f).await;
    let reply = until(ws, |e| {
        e.kind == FrameType::Standard(StandardFrameType::SessionAttached)
            && if session.is_empty() {
                e.payload.get("created") == Some(&Value::Bool(true))
            } else {
                e.session_id == session
            }
    })
    .await;
    (reply.session_id, f.id)
}

async fn start() -> (
    Arc<NorteCodeRaepHost>,
    std::net::SocketAddr,
    tokio::task::JoinHandle<()>,
) {
    let host = test_host(Some("fixture"));
    let app = router(host.clone());
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("local WebSocket fixture");
    let addr = listener.local_addr().expect("local WebSocket fixture");
    let server = tokio::spawn(async move {
        axum::serve(listener, app)
            .await
            .expect("local WebSocket fixture");
    });
    (host, addr, server)
}

#[tokio::test]
async fn websocket_routes_exact_lease_detach_with_shared_label_and_idle_delivery() {
    let (host, addr, server) = start().await;
    let mut a = socket(addr).await;
    let mut b = socket(addr).await;
    let (shared, lease_a) = attach(&mut a, "").await;
    let (_, lease_b) = attach(&mut b, &shared).await;
    let (other, _) = attach(&mut a, "").await;
    send(
        &mut a,
        &cmd(&shared, StandardFrameType::SessionDetach, json!({})),
    )
    .await;
    // A second command is an explicit barrier: there is no wire reply for detach.
    let denied = cmd(&shared, StandardFrameType::SessionDetach, json!({}));
    send(&mut a, &denied).await;
    until(&mut a, |f| {
        f.reference.as_ref() == Some(&denied.id)
            && f.kind == FrameType::Standard(StandardFrameType::Error)
    })
    .await;
    assert!(!host.holds_stream(&shared, &lease_a));
    assert!(host.holds_stream(&shared, &lease_b));
    let b_frame = host
        .emit(&shared, StandardFrameType::Ack, json!({"marker":1}))
        .await
        .expect("local WebSocket fixture");
    let a_frame = host
        .emit(&other, StandardFrameType::Ack, json!({"marker":2}))
        .await
        .expect("local WebSocket fixture");
    until(&mut b, |f| f.id == b_frame.id).await;
    until(&mut a, |f| {
        assert_ne!(f.id, b_frame.id);
        f.id == a_frame.id
    })
    .await;
    a.close(None).await.expect("local WebSocket fixture");
    b.close(None).await.expect("local WebSocket fixture");
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while host.live_session_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("disconnect released both sockets");
    server.abort();
}

#[tokio::test]
async fn websocket_routes_cap_rejects_before_allocation_and_allows_replacement() {
    let (host, addr, server) = start().await;
    let mut ws = socket(addr).await;
    let mut ids = Vec::new();
    for _ in 0..16 {
        ids.push(attach(&mut ws, "").await);
    }
    assert_eq!(host.live_session_count(), 16);
    let extra = cmd(
        "",
        StandardFrameType::SessionAttach,
        json!({"agent_id":"norte-code","mode":"observer"}),
    );
    send(&mut ws, &extra).await;
    let err = until(&mut ws, |f| f.reference.as_ref() == Some(&extra.id)).await;
    assert_eq!(
        err.payload.get("code").and_then(Value::as_str),
        Some("SESSION_BUSY")
    );
    assert_eq!(host.live_session_count(), 16);
    let (id, old) = ids.first().expect("first attached session");
    let (_, replacement) = attach(&mut ws, id).await;
    // The previous lease was allowed to observe the replacement attach event.
    // Flush that command before checking the committed registry state.
    let barrier = cmd(
        "",
        StandardFrameType::SessionAttach,
        json!({"agent_id":"norte-code","mode":"observer"}),
    );
    send(&mut ws, &barrier).await;
    until(&mut ws, |f| f.reference.as_ref() == Some(&barrier.id)).await;
    assert!(!host.holds_stream(id, old));
    assert!(host.holds_stream(id, &replacement));
    for (session, _) in &ids {
        let marker = host
            .emit(session, StandardFrameType::Ack, json!({"cap_marker":true}))
            .await
            .expect("local WebSocket fixture");
        until(&mut ws, |f| f.id == marker.id).await;
    }
    ws.close(None).await.expect("local WebSocket fixture");
    server.abort();
}

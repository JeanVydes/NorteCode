//! Local HTTP receipts are distinct from logical model calls in the ledger.
use super::*;
use crate::VendorModels;
use crate::service::inference::{SubmittedOpening, SubmittedRoute};
use norte_code_core::request_record::RequestStatus;
use norte_code_wire::TurnPhaseName;
use norte_testing::files_server::{Answer, Server};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

async fn native_service(base: &str) -> (Arc<Service>, Arc<SqliteStore>, SessionKey) {
    let store = Arc::new(SqliteStore::in_memory().await.unwrap());
    let mut route = spec("scripted");
    route.endpoint = base.to_owned();
    route.auth = Some(norte_code_wire::catalog::AuthKind::Disabled);
    route.api_key = ApiKey::new(String::new());
    route.http.connect_max_retries = 3;
    let service = Service::with_directory(
        closed_profile(),
        catalog(),
        Some(route),
        Arc::new(VendorModels),
        store.clone(),
        store.clone(),
        store.clone(),
        "system",
    )
    .await
    .unwrap();
    let key = service.start_session(Some("named".into())).await.unwrap();
    (Arc::new(service), store, key)
}

async fn read_post(socket: &mut TcpStream) {
    let mut reader = BufReader::new(socket.take(32 * 1024));
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    assert_eq!(line, "POST /chat/completions HTTP/1.1\r\n");
    let mut length = None;
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some((key, value)) = line.split_once(':')
            && key.eq_ignore_ascii_case("content-length")
        {
            length = Some(value.trim().parse::<usize>().unwrap());
        }
    }
    let size = length.unwrap();
    assert!(size <= 16 * 1024);
    let mut bytes = vec![0; size];
    reader.read_exact(&mut bytes).await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["model"], "scripted");
    assert!(body.get("tools").is_none());
    let history = body["messages"].as_array().unwrap();
    assert_eq!(history.first().unwrap()["role"], "system");
    let user = history.last().unwrap();
    assert_eq!(user["role"], "user");
    assert!(user["content"].to_string().contains("\"same\""));
}

#[tokio::test]
async fn submitted_native_reserves_until_response_head_not_stream_completion() {
    timeout(WAIT, native_turn()).await.unwrap();
}

async fn native_turn() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (service, store, key) = native_service(&base).await;
    let other = service.start_session(Some("other".into())).await.unwrap();
    let target = service.sessions.route_target(&key).unwrap();
    let (sender, receiver) = oneshot::channel();
    let execution = service
        .submit_text_input(key.clone(), "same".into(), identity(), move |id, reader| {
            assert!(sender.send((id, reader)).is_ok());
        })
        .await
        .unwrap();
    let (id, reader) = receiver.await.unwrap();
    assert_eq!(execution, id);
    let (mut socket, _) = listener.accept().await.unwrap();
    read_post(&mut socket).await;
    let current = service.configuration.active();
    assert!(service.configuration.edit(|_| Ok(())).is_err());
    assert!(
        service
            .bind_plugin_configuration(Arc::new(reservation::Publisher))
            .is_err()
    );
    assert!(service.plugin_configuration.get().is_none());
    assert!(Arc::ptr_eq(&current, &service.configuration.active()));
    assert_route_busy(&service, &key, target).await;
    change_next_request(&service, &other).await.unwrap();

    socket.write_all(concat!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"ok\"},\"finish_reason\":null}]}\n\n"
    ).as_bytes()).await.unwrap();
    let (cursor, first) = reader.next(None).await.unwrap().unwrap();
    assert!(matches!(first, TurnFact::Started(1)));
    let (mut cursor, phase) = reader.next(Some(cursor)).await.unwrap().unwrap();
    assert!(matches!(phase, TurnFact::Phase(TurnPhaseName::Responding)));
    change_next_request(&service, &key).await.unwrap();
    service.configuration.edit(|_| Ok(())).unwrap();
    socket
        .write_all(
            concat!(
                "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    socket.shutdown().await.unwrap();
    let mut text = String::new();
    loop {
        let (next, fact) = reader.next(Some(cursor)).await.unwrap().unwrap();
        cursor = next;
        match fact {
            TurnFact::Text { text: part, .. } => text.push_str(&part),
            TurnFact::Finished {
                committed: true,
                cancelled: false,
                error: None,
                ..
            } => break,
            TurnFact::Opened(_) | TurnFact::Closed(_) => {}
            _ => panic!("expected committed native answer"),
        }
    }
    assert_eq!(text, "ok");
    assert!(reader.next(Some(cursor)).await.unwrap().is_none());
    assert_eq!(retry(&service, &key).await.unwrap(), execution);
    let rows = store.requests(None).await.unwrap();
    assert!(matches!(rows.as_slice(), [row] if row.status == RequestStatus::Ok));
    assert!(listener.accept().now_or_never().is_none());
    service.shutdown().await.unwrap();
}

async fn change_next_request(service: &Service, key: &SessionKey) -> Result<(), ServiceError> {
    service
        .set_reasoning(
            2,
            key.clone(),
            ReasoningScope::Message,
            ProtocolReasoning::Automatic,
        )
        .await
        .map(drop)
}

async fn assert_route_busy(service: &Service, key: &SessionKey, target: SessionId) {
    // A switch that checked the route before the opening also loses at commit.
    assert!(matches!(
        service
            .sessions
            .edit_route(key, target, |_| panic!("stale mutation")),
        Err(ServiceError::SessionBusy)
    ));
    assert!(matches!(
        service.set_model(key, spec("scripted")).await,
        Err(ServiceError::SessionBusy)
    ));
    assert!(matches!(
        service
            .set_model_event(1, key.clone(), "test".into(), "scripted".into())
            .await,
        Err(ServiceError::SessionBusy)
    ));
    assert!(matches!(
        change_next_request(service, key).await,
        Err(ServiceError::SessionBusy)
    ));
    assert!(
        service
            .sessions
            .read(key, |record| {
                record.durable.pending_model.is_none() && record.durable.pending_reasoning.is_none()
            })
            .unwrap()
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Permit {
    Missing,
    Expired,
    Cancelled,
    Live,
}

#[tokio::test]
async fn native_transport_requires_the_live_opening_and_never_replays_a_post() {
    for (permit, status) in [
        (Permit::Missing, "200 OK"),
        (Permit::Expired, "200 OK"),
        (Permit::Cancelled, "200 OK"),
        (Permit::Live, "307 Temporary Redirect"),
        (Permit::Live, "503 Service Unavailable"),
    ] {
        timeout(WAIT, transport(permit, status)).await.unwrap();
    }
}

// Isolate the last gate: exercise the same prepared engine without an outer
// reservation callback. A model call may fail before HTTP sees any request.
async fn transport(permit: Permit, status: &'static str) {
    let server = Server::start(vec![
        Answer::status(status)
            .with_header("location", "/unexpected")
            .with_header("retry-after", "0"),
    ]);
    let (service, store, key) = native_service(&server.base).await;
    let current = service.configuration.active();
    let cancellation = CancellationToken::new();
    let opening = Arc::new(SubmittedOpening::new(cancellation.clone()));
    let spec = current.default_spec.as_ref().unwrap();
    let route = SubmittedRoute::new((current.revision(), spec), opening.clone());
    let engine = service.live_engine(&key, None, None, Some(&route)).unwrap();
    let id = store.sessions().await.unwrap().pop().unwrap().norte;
    let session = engine.session(id).await.unwrap();
    let guard = if permit == Permit::Missing {
        None
    } else {
        let guard = opening
            .authorize(Arc::new(service.configuration.reserve(&current).unwrap()))
            .unwrap();
        if permit == Permit::Cancelled {
            cancellation.cancel();
        }
        (permit != Permit::Expired).then_some(guard)
    };
    let (sender, _events) = tokio::sync::mpsc::channel(16);
    for attempt in 0..2 {
        let response = engine
            .generate(
                &session,
                vec![Message::user("same")],
                &norte::model::TurnOptions::default(),
                &sender,
                &CancellationToken::new(),
            )
            .await;
        if permit == Permit::Live && attempt == 0 {
            assert!(matches!(response, Err(norte::Error::Provider(_))));
        } else {
            assert!(
                matches!(response, Err(norte::Error::InvalidInput(reason)) if reason == "provider dispatch not authorized")
            );
        }
    }
    drop(guard);
    let logical = service.telemetry.take(id);
    assert_eq!(logical.len(), 2);
    assert!(logical.iter().all(|row| row.status == RequestStatus::Error));
    let seen = server.recorded();
    assert_eq!(seen.len(), usize::from(permit == Permit::Live));
    if let Some(post) = seen.first() {
        assert_eq!((post.method(), post.path()), ("POST", "/chat/completions"));
    }
    service.configuration.edit(|_| Ok(())).unwrap();
    service.shutdown().await.unwrap();
}

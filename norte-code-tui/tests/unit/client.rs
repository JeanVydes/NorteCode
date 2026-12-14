//! Send failures are reported, never discarded.

use std::sync::Arc;
use std::time::Duration;

use norte_code_client::RestClient;
use norte_code_wire::SessionKey;
use norte_code_wire::events::*;
use tokio::sync::mpsc;

use super::{ClientEvent, StreamRecovery, drive_stream, retry_delay, send_prompt};
use futures_util::stream;

#[tokio::test]
async fn a_refused_send_reports_send_failed() {
    let api = Arc::new(RestClient::new("http://127.0.0.1:1", "token").expect("a local URL parses"));
    let (events, mut receiver) = mpsc::channel(4);
    send_prompt(
        &api,
        &events,
        &SessionKey::new("s1"),
        1,
        "hello".to_owned(),
        Vec::new(),
        "steer".to_owned(),
    )
    .await;
    assert!(matches!(
        receiver.recv().await,
        Some(ClientEvent::Session { target, event }) if target.as_str() == "s1"
            && matches!(event.as_ref(), ClientEvent::SendFailed { reason } if reason.to_string().contains("message refused"))
    ));
}

#[test]
fn retry_delay_doubles_from_the_configured_base_and_stops_at_the_configured_cap() {
    let reconnect = crate::test_support::reconnect_config(700, 4_000);

    assert_eq!(retry_delay(&reconnect, 0), Duration::from_millis(700));
    assert_eq!(retry_delay(&reconnect, 1), Duration::from_millis(1_400));
    assert_eq!(retry_delay(&reconnect, 2), Duration::from_millis(2_800));
    assert_eq!(retry_delay(&reconnect, 3), Duration::from_millis(4_000));
}

#[test]
fn retry_delay_never_shifts_past_the_sixth_attempt() {
    let reconnect = crate::test_support::reconnect_config(100, 100_000);

    assert_eq!(retry_delay(&reconnect, 6), Duration::from_millis(6_400));
    assert_eq!(retry_delay(&reconnect, 20), Duration::from_millis(6_400));
}

#[tokio::test]
async fn a_stalled_session_does_not_block_events_from_another_session() {
    let (events_tx, mut events_rx) = mpsc::channel(8);
    let api = Arc::new(RestClient::new("http://127.0.0.1:1", "").expect("URL"));
    let mut hub = crate::connection_hub::ConnectionHub::default();
    let stalled = SessionKey::new("stalled");
    let live = SessionKey::new("live");
    for key in [&stalled, &live] {
        let api = Arc::clone(&api);
        let mut stream: norte_code_client::EventStream = if key == &stalled {
            Box::pin(stream::pending())
        } else {
            Box::pin(stream::iter([norte_code_wire::ServerEvent {
                request_id: 0,
                session: Some(key.clone()),
                kind: norte_code_wire::ServerEventKind::TurnStarted(TurnStarted { turn: Some(1) }),
            }
            .into()]))
        };
        assert!(
            hub.mount(key, events_tx.clone(), move |target, events, retry, _| {
                Box::pin(async move {
                    drive_stream(
                        &mut stream,
                        &events,
                        &target,
                        &api,
                        &mut StreamRecovery::default(),
                        &retry,
                        &mut None,
                    )
                    .await;
                })
            })
        );
    }

    let received = tokio::time::timeout(Duration::from_secs(1), events_rx.recv())
        .await
        .expect("live event forwarded");
    assert!(matches!(received, Some(ClientEvent::Session { target, .. }) if target == live));
    hub.unmount(&stalled).await;
}

#[tokio::test]
async fn mounting_a_session_that_already_streams_keeps_the_open_stream() {
    let (events_tx, _events_rx) = mpsc::channel(8);
    let mut hub = crate::connection_hub::ConnectionHub::default();
    let key = SessionKey::new("open");
    let open = |_: SessionKey,
                _: mpsc::Sender<ClientEvent>,
                _: Arc<tokio::sync::Notify>,
                _: Arc<std::sync::atomic::AtomicBool>| {
        Box::pin(async {}) as crate::connection_hub::BoxFuture
    };

    assert!(hub.mount(&key, events_tx.clone(), open));
    assert!(!hub.mount(&key, events_tx, open));
}

#[test]
fn a_missing_terminal_reloads_from_an_idle_attachment_without_another_turn() {
    use norte_code_wire::PublicTurnId;
    use norte_code_wire::{ErrorCode, ServerEventKind as Kind, TurnPhaseName};
    let event = |kind, id: &str| {
        let mut received: norte_code_client::DecodedEvent = norte_code_client::ReceivedEvent {
            request_id: 0,
            session: Some(SessionKey::new("s")),
            kind,
        }
        .into();
        received.turn_id = PublicTurnId::new(id).ok();
        received
    };
    let mut recovery = StreamRecovery::default();
    assert!(!recovery.observe(&event(
        Kind::TurnPhase(TurnPhase {
            turn: None,
            phase: TurnPhaseName::Started
        }),
        "parent"
    )));
    assert!(!recovery.observe(&event(
        Kind::Error(ErrorEvent {
            code: ErrorCode::ReplayUnavailable,
            message: "gap".into()
        }),
        ""
    )));
    assert!(!recovery.observe(&event(
        Kind::TurnStopped(TurnStopped {
            turn: None,
            reason: "cancelled".into()
        }),
        "queued-other"
    )));
    let snapshot = event(
        Kind::AttachmentState(AttachmentStateEvent {
            client_id: None,
            revoked: false,
            mode: norte_code_wire::ControlRole::Observer,
            active_turn: None,
        }),
        "",
    );
    assert!(recovery.observe(&snapshot));
    assert!(!recovery.observe(&snapshot));
}

//! The live event queue stays bounded without dropping terminal events.

use std::time::Duration;

use futures_util::StreamExt;
use norte_code_wire::ServerEventKind;

use super::super::mock_host;
use super::RemoteClient;

#[tokio::test]
async fn a_finished_turn_keeps_the_event_stream_open() {
    let host = mock_host::start_with_stream().await;
    let client = RemoteClient::new(host.base_url.clone(), None, None).expect("client");
    let mut events = client
        .open_events_of("session-1")
        .await
        .expect("event stream");

    let first = tokio::time::timeout(Duration::from_secs(2), events.next())
        .await
        .expect("a terminal frame arrives")
        .expect("a decoded event");
    assert!(matches!(first.kind, ServerEventKind::TurnFinished { .. }));

    assert!(
        tokio::time::timeout(Duration::from_millis(200), events.next())
            .await
            .is_err(),
        "a finished turn must not close the attachment"
    );
}

#[tokio::test]
async fn a_sequence_gap_reopens_from_the_last_contiguous_event() {
    let host = mock_host::start_with_gap().await;
    let client = RemoteClient::new(host.base_url.clone(), None, None).expect("client");
    let mut first = client
        .open_events_of("session-1")
        .await
        .expect("first stream");
    let first_event = first.next().await.expect("first frame");
    assert_eq!(
        first_event.turn_id.as_ref().map(raep_types::TurnId::as_str),
        Some("opaque-replayed-turn")
    );
    assert!(matches!(&first_event.kind, ServerEventKind::Delta(delta) if delta.turn == Some(9)));
    assert!(first.next().await.is_none());
    assert_eq!(client.last_seq("session-1"), Some(1));
    let mut replay = client
        .open_events_of("session-1")
        .await
        .expect("replay stream");
    for seq in [2, 3] {
        let recovered = replay.next().await.expect("replayed frame");
        assert_eq!(recovered.seq, Some(seq));
        assert_eq!(recovered.turn_id, first_event.turn_id);
        assert!(matches!(&recovered.kind, ServerEventKind::Delta(delta) if delta.turn == Some(9)));
    }
    assert_eq!(client.last_seq("session-1"), Some(3));
}

#[tokio::test]
async fn an_unrecoverable_gap_is_reported_and_the_stream_can_continue() {
    let host = mock_host::start_with_truncated_gap().await;
    let client = RemoteClient::new(host.base_url.clone(), None, None).expect("client");
    let mut first = client
        .open_events_of("session-1")
        .await
        .expect("first stream");
    assert!(first.next().await.is_some());
    assert!(first.next().await.is_none());
    let mut replay = client
        .open_events_of("session-1")
        .await
        .expect("replay stream");
    let warning = replay.next().await.expect("gap warning");
    assert!(matches!(
        &warning.kind,
        ServerEventKind::Error(error) if error.code == norte_code_wire::ErrorCode::ReplayUnavailable
    ));
    assert!(replay.next().await.is_some());
    assert_eq!(client.last_seq("session-1"), Some(3));
}

#[tokio::test]
async fn dropping_a_stream_does_not_acknowledge_its_undelivered_frames() {
    let host = mock_host::start_with_gap().await;
    let client = RemoteClient::new(host.base_url, None, None).expect("client");
    let mut first = client
        .open_events_of("session-1")
        .await
        .expect("first stream");
    assert!(first.next().await.is_some());
    assert!(first.next().await.is_none());

    let mut replay = client
        .open_events_of("session-1")
        .await
        .expect("replay stream");
    assert!(replay.next().await.is_some());
    drop(replay);
    assert_eq!(client.last_seq("session-1"), Some(2));

    let mut resumed = client
        .open_events_of("session-1")
        .await
        .expect("resumed stream");
    assert!(resumed.next().await.is_some());
    assert_eq!(client.last_seq("session-1"), Some(3));
}

#[tokio::test]
async fn a_restarted_host_can_stream_again_from_a_lower_sequence() {
    let host = mock_host::start_with_sequence_reset().await;
    let client = RemoteClient::new(host.base_url, None, None).expect("client");
    let mut first = client
        .open_events_of("session-1")
        .await
        .expect("first stream");
    assert!(first.next().await.is_some());
    drop(first);
    assert_eq!(client.last_seq("session-1"), Some(10));

    let mut next = client
        .open_events_of("session-1")
        .await
        .expect("new stream");
    assert!(matches!(
        next.next().await.map(|event| event.event.kind),
        Some(ServerEventKind::Error(error)) if error.code == norte_code_wire::ErrorCode::ReplayUnavailable
    ));
    assert!(matches!(
        next.next().await.map(|event| event.event.kind),
        Some(ServerEventKind::AttachmentState(_))
    ));
    assert!(matches!(
        next.next().await.map(|event| event.event.kind),
        Some(ServerEventKind::Delta { .. })
    ));
    assert_eq!(client.last_seq("session-1"), Some(2));
}

#[tokio::test]
async fn malformed_frame_stops_before_later_frames_and_resumes_from_last_good_cursor() {
    let host = mock_host::start_with_corrupt_frame().await;
    let client = RemoteClient::new(host.base_url, None, None).expect("client");
    let mut stream = client.open_events_of("session-1").await.unwrap();
    assert!(matches!(
        stream.next().await.map(|e| e.event.kind),
        Some(ServerEventKind::Delta(_))
    ));
    assert!(
        matches!(stream.next().await.map(|e| e.event.kind), Some(ServerEventKind::Error(e)) if e.code == norte_code_wire::ErrorCode::ReplayUnavailable)
    );
    assert!(stream.next().await.is_none());
    assert_eq!(client.last_seq("session-1"), Some(1));
    let mut replay = client.open_events_of("session-1").await.unwrap();
    assert!(matches!(
        replay.next().await.map(|e| e.event.kind),
        Some(ServerEventKind::Delta(_))
    ));
    assert_eq!(client.last_seq("session-1"), Some(2));
}

#[tokio::test]
async fn publication_warnings_resume_without_acknowledging_unseen_frames() {
    for durable in [false, true] {
        let host = mock_host::start_with_publication_gap(durable).await;
        let client = RemoteClient::new(host.base_url, None, None).expect("client");
        let id = "session-1";
        let mut first = client.open_events_of(id).await.expect("first attachment");
        assert_eq!(first.next().await.expect("first frame").seq, Some(1));
        let warning = first.next().await.expect("publication warning");
        assert!(
            matches!(&warning.kind, ServerEventKind::Error(error) if error.code == norte_code_wire::ErrorCode::ReplayUnavailable)
        );
        assert_eq!(warning.seq, durable.then_some(2));
        assert!(
            first.next().await.is_none(),
            "request a fresh snapshot before any later event"
        );
        let (cursor, next) = if durable { (2, 3) } else { (1, 2) };
        assert_eq!(client.last_seq(id), Some(cursor));
        let mut replay = client.open_events_of(id).await.expect("reconnect");
        let truncated = replay
            .next()
            .await
            .expect("snapshot warns about missing history");
        assert!(
            matches!(&truncated.kind, ServerEventKind::Error(error) if error.code == norte_code_wire::ErrorCode::ReplayUnavailable)
        );
        assert!(
            matches!(&replay.next().await.expect("live attachment state").kind, ServerEventKind::AttachmentState(state) if state.active_turn.is_none())
        );
        assert_eq!(
            client.last_seq(id),
            Some(cursor),
            "snapshot alone is not delivery"
        );
        let resumed = replay.next().await.expect("next retained event");
        assert!(matches!(&resumed.kind, ServerEventKind::Delta(_)));
        assert_eq!(resumed.seq, Some(next));
    }
}

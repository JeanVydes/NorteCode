use norte_code_wire::*;

#[test]
fn a_steer_applied_event_round_trips() {
    let event = ServerEvent::new(
        1,
        Some(SessionKey::new("s")),
        ServerEventKind::SteerApplied(SteerApplied {
            ids: vec!["one".to_owned()],
            messages: vec!["hello".to_owned()],
        }),
    );
    let json = serde_json::to_string(&event).expect("serialize");
    let back: ServerEvent = serde_json::from_str(&json).expect("deserialize");
    assert!(matches!(
        back.kind,
        ServerEventKind::SteerApplied(applied)
            if applied.ids == ["one"] && applied.messages == ["hello"]
    ));
}

#[test]
fn a_retry_event_round_trips() {
    let event = ServerEvent::new(
        1,
        Some(SessionKey::new("s")),
        ServerEventKind::RetryScheduled(RetryScheduled {
            turn: 3,
            attempt: 2,
            delay_ms: 1_500,
            reason: "rate limited".to_owned(),
        }),
    );
    let json = serde_json::to_string(&event).expect("serialize");
    assert!(json.contains("\"event\":\"retry_scheduled\""));
    let back: ServerEvent = serde_json::from_str(&json).expect("deserialize");
    match back.kind {
        ServerEventKind::RetryScheduled(retry) => {
            let (turn, attempt, delay_ms) = (retry.turn, retry.attempt, retry.delay_ms);
            assert_eq!((turn, attempt, delay_ms), (3, 2, 1_500));
            assert_eq!(retry.reason, "rate limited");
        }
        other => panic!("expected a retry, got {other:?}"),
    }
}

#[test]
fn a_retry_start_round_trips() {
    let event = ServerEvent::new(
        1,
        Some(SessionKey::new("s")),
        ServerEventKind::RetryStarted(RetryStarted {
            turn: 3,
            attempt: 2,
        }),
    );
    let json = serde_json::to_string(&event).expect("serialize");
    assert!(json.contains("\"event\":\"retry_started\""));
    let back: ServerEvent = serde_json::from_str(&json).expect("deserialize");
    assert!(matches!(
        back.kind,
        ServerEventKind::RetryStarted(retry) if retry.turn == 3 && retry.attempt == 2
    ));
}

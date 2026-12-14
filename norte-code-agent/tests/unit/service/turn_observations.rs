//! The execution owner, not a transport or a consuming reader, publishes each fact.
use super::*;
#[path = "turn_committed.rs"]
mod turn_committed;
use crate::service::turn::observations::{MAX_FACTS, MAX_TEXT_BYTES, MAX_WINDOWS};
use futures_util::FutureExt;

async fn read_all(turn: &ObservedTurn) -> Vec<TurnFact> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut facts = Vec::new();
        let mut cursor = None;
        while let Some((next, fact)) = turn.next(cursor).await.expect("read") {
            let again = turn.next(cursor).await.expect("replay").expect("same fact");
            assert!(again == (next, fact.clone()));
            facts.push(fact);
            cursor = Some(next);
        }
        facts
    })
    .await
    .expect("runner settled")
}

#[tokio::test]
async fn embedded_execution_replays_the_same_public_facts_without_a_consumer() {
    let direct = service();
    let direct_key = direct
        .start_session(Some("fixture".into()))
        .await
        .expect("session");
    let raw = send(&direct, &direct_key, "hello").await;
    let phases = raw.iter().filter_map(|event| match &event.kind {
        ServerEventKind::TurnPhase(phase) => Some(phase.phase),
        _ => None,
    });
    let service = service();
    let key = service
        .start_session(Some("fixture".into()))
        .await
        .expect("session");
    let observed = service
        .observe_text_turn(key.clone(), "hello".into())
        .await
        .expect("admit");
    tokio::time::timeout(Duration::from_secs(5), service.wait_turn_slot(&key))
        .await
        .expect("no reader was polling")
        .expect("released");
    let facts = read_all(&observed).await;
    assert!(matches!(facts.first(), Some(TurnFact::Started(1))));
    assert!(matches!(
        facts.last(),
        Some(TurnFact::Finished {
            committed: true,
            cancelled: false,
            error: None,
            policy_stopped: false,
            ..
        })
    ));
    let text: String = facts
        .iter()
        .filter_map(|fact| match fact {
            TurnFact::Text { text, .. } => Some(text.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "Hello");
    assert!(phases.eq(facts.iter().filter_map(|fact| match fact {
        TurnFact::Phase(phase) => Some(*phase),
        _ => None,
    })));
    assert!(facts == read_all(&observed).await);
    let cursor = observed.next(None).await.expect("read").expect("start").0;
    let foreign = ObservedTurn(service.turns.windows.reserve().expect("window"));
    assert!(matches!(
        foreign.next(Some(cursor)).await,
        Err(TurnReadError::InvalidCursor)
    ));
}

#[tokio::test]
async fn dropping_a_pending_read_is_not_cancellation_or_acknowledgement() {
    let started = Arc::new(tokio::sync::Notify::new());
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let model = Arc::new(StallingModel {
        inner: Arc::new(ScriptedModel::new(scripted_model().reference().clone())),
        started: Arc::clone(&started),
        dropped: Arc::clone(&dropped),
    });
    let (service, _) = persistent_service_with_config(config(), model).await;
    let key = service
        .start_session(Some("fixture".into()))
        .await
        .expect("session");
    let observed = service
        .observe_text_turn(key.clone(), "pause".into())
        .await
        .expect("admit");
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("provider pending");
    let (cursor, first) = observed.next(None).await.expect("read").expect("start");
    assert!(observed.next(Some(cursor)).now_or_never().is_none());
    assert!(!dropped.load(std::sync::atomic::Ordering::SeqCst));
    assert!(observed.next(None).await.expect("replay") == Some((cursor, first)));
    assert!(service.cancel_active_turn(&key, 1));
    let facts = read_all(&observed).await;
    assert!(matches!(
        facts.last(),
        Some(TurnFact::Finished {
            cancelled: true,
            ..
        })
    ));
}

#[tokio::test]
async fn readers_are_charged_but_never_pin_the_next_runner() {
    let service = service();
    let key = service
        .start_session(Some("fixture".into()))
        .await
        .expect("session");
    let mut held = (0..MAX_WINDOWS)
        .map(|_| service.turns.windows.reserve().expect("reserve"))
        .collect::<Vec<_>>();
    assert!(matches!(
        service
            .observe_text_turn(key.clone(), "capacity".into())
            .await,
        Err(ObserveError::Capacity)
    ));
    assert!(!service.turn_busy(&key));
    drop(held.pop());
    let observed = service
        .observe_text_turn(key.clone(), "first actual input".into())
        .await
        .expect("reclaimed");
    let facts = read_all(&observed).await;
    assert!(matches!(facts.first(), Some(TurnFact::Started(1))));
    let _next = service.turns.try_admit(&key).expect("free gate");
    assert!(matches!(
        service.turns.windows.reserve(),
        Err(ObserveError::Capacity)
    ));
    drop(observed);
    assert!(service.turns.windows.reserve().is_ok());
}

#[tokio::test]
async fn bounded_prefix_never_skips_missing_facts_or_exposes_private_data() {
    let service = service();
    let turn = || ObservedTurn(service.turns.windows.reserve().expect("reserve"));
    let large = turn();
    let full = crate::runtime::Node::message(Message::assistant("a".repeat(MAX_TEXT_BYTES)), None);
    large.0.committed(full.id, Some(&full));
    let extra = crate::runtime::Node::message(Message::assistant("x"), None);
    large.0.committed(extra.id, Some(&extra));
    let mut cursor = None;
    for _ in 0..3 {
        cursor = Some(large.next(cursor).await.expect("read").expect("limit").0);
    }
    assert!(matches!(large.next(cursor).await, Err(TurnReadError::Gap)));
    let many = turn();
    for _ in 0..MAX_FACTS {
        many.0
            .record(ServerEventKind::TurnPhase(norte_code_wire::TurnPhase {
                turn: 1,
                phase: norte_code_wire::TurnPhaseName::Started,
            }));
    }
    let mut cursor = None;
    for _ in 1..MAX_FACTS {
        cursor = Some(many.next(cursor).await.expect("read").expect("prefix").0);
    }
    assert!(matches!(many.next(cursor).await, Err(TurnReadError::Gap)));
    let private = turn();
    private.0.record(ServerEventKind::Delta(DeltaEvent {
        turn: 1,
        delta: Delta::Reasoning {
            index: 0,
            text: "private".into(),
        },
    }));
    private.0.record(ServerEventKind::Delta(DeltaEvent {
        turn: 1,
        delta: Delta::ToolArguments {
            index: 1,
            call_id: "id".into(),
            arguments: "private".into(),
        },
    }));
    private.0.release();
    assert!(matches!(
        private.next(None).await,
        Err(TurnReadError::Indeterminate)
    ));
}

#[tokio::test]
async fn retained_watchdog_wakes_waiters_without_publishing_or_releasing_the_runner() {
    let service = service();
    let key = service
        .start_session(Some("fixture".into()))
        .await
        .expect("session");
    let mut raw = service.delegation_rx_take().expect("sole raw observer");
    let observed = ObservedTurn(service.turns.windows.reserve().expect("reserve"));
    let owner = service.turns.try_admit(&key).expect("admission");
    owner.observe(Arc::clone(&observed.0));
    owner.start(1);
    assert!(service.cancel_active_turn(&key, 1));
    let result = tokio::time::timeout(Duration::from_secs(6), observed.next(None))
        .await
        .expect("watchdog");
    assert!(matches!(result, Err(TurnReadError::Indeterminate)));
    assert!(raw.recv().now_or_never().is_none());
    assert!(service.turns.try_admit(&key).is_err());
    drop(owner);
    assert!(service.turns.try_admit(&key).is_ok());
}

#[tokio::test]
async fn dropping_the_last_reader_cannot_cancel_or_backpressure_the_runner() {
    let model =
        Arc::new(ScriptedModel::new(scripted_model().reference().clone()).turn_deltas(["x"; 320]));
    let (service, store) = persistent_service_with_config(config(), model).await;
    let key = service
        .start_session(Some("fixture".into()))
        .await
        .expect("session");
    let reader = service
        .observe_text_turn(key.clone(), "run".into())
        .await
        .expect("admit");
    drop(reader);
    tokio::time::timeout(Duration::from_secs(8), service.wait_turn_slot(&key))
        .await
        .expect("no channel backpressure")
        .expect("released");
    let rows = store.sessions().await.expect("terminal directory");
    let stats = rows
        .iter()
        .find(|row| row.key == key.as_str())
        .and_then(|row| row.stats.as_ref())
        .expect("stats");
    assert_eq!(stats.pending_terminal_turn, None);
    assert_eq!(stats.turn_boundaries.len(), 1);
    let requests = store.requests(Some(key.as_str())).await.expect("requests");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].status, RequestStatus::Ok);
}

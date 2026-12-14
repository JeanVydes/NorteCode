//! A cancelled turn's watchdog must never close a later turn.

use super::*;

#[path = "turn_observations.rs"]
mod turn_observations;

/// The turn a watchdog was armed for is gone and another one owns the session:
/// closing the old one must leave the new one's turn and phase alone.
#[tokio::test]
async fn a_watchdog_does_not_close_a_later_turn() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn_text("done"));
    let (service, _store) = persistent_service_with_config(config(), model).await;
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created[0].session.clone().expect("session");

    // Turn 7 was cancelled and its watchdog is still asleep.
    let first = service.turns.admit(&key).await.expect("admission");
    first.start(7);
    let watchdog = service.turns.cancel(&key).expect("cancelled");
    drop(first);
    // Turn 8 began in the meantime.
    let next = service.turns.admit(&key).await.expect("admission");
    service
        .begin_terminal_turn(&key, 8, None)
        .await
        .expect("journal the new runner");
    next.start(8);
    assert!(watchdog.claim().is_none());
    service
        .set_phase(&key, norte_code_wire::Phase::Running)
        .await;

    assert!(!service.cancel_active_turn(&key, 7));

    assert_eq!(
        service.active_turn(&key),
        Some(8),
        "the later turn keeps the session"
    );
    assert_eq!(
        service.session_phase(&key),
        norte_code_wire::Phase::Running,
        "its phase is not reset under it"
    );

    // And the watchdog of the turn that really is current does close it.
    assert!(service.cancel_active_turn(&key, 8));
    tokio::time::timeout(std::time::Duration::from_secs(6), async {
        while service.active_turn(&key).is_some() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("watchdog publishes");
    assert_eq!(service.active_turn(&key), None);
    assert_eq!(
        service.session_phase(&key),
        norte_code_wire::Phase::Running,
        "watchdog cancelled delivery, not the still-owned graph"
    );
    assert!(service.turns.try_admit(&key).is_err());
    drop(next);
    let _exclusive = service.turns.try_admit(&key).expect("runner released");
    assert!(
        service
            .recover_pending_terminal(&key)
            .await
            .expect("reconcile")
    );
    assert_eq!(service.session_phase(&key), norte_code_wire::Phase::Idle);
}

/// An interrupted preflight must not leave a token behind. A terminal publisher
/// keeps exclusivity even if its runner is dropped before it finishes sending.
#[tokio::test]
async fn admission_covers_preflight_and_terminal_publication() {
    let service = service();
    let key = SessionKey::new("lease-test");
    let first = service.turns.admit(&key).await.expect("admit");
    let signal = first.cancellation();
    let watchdog = service
        .turns
        .cancel(&key)
        .expect("preflight is cancellable");
    assert!(signal.is_cancelled());
    drop(first);
    assert!(service.turns.cancellation(&key).is_none());

    let next = service.turns.admit(&key).await.expect("readmit");
    next.start(3);
    assert!(watchdog.claim().is_none());
    let publication = service.turns.publish(&key, 3).expect("one publisher");
    assert!(service.turns.publish(&key, 3).is_none());
    assert!(!publication.cancelled);
    assert!(
        service.turns.cancel_active(&key, 3).is_none(),
        "cannot cancel a terminal result already being delivered"
    );
    drop(next);
    assert_eq!(service.active_turn(&key), Some(3));
    assert!(service.turns.busy(&key));
    drop(publication);
    assert!(!service.turns.busy(&key));
    assert_eq!(service.active_turn(&key), None);
}

/// A terminal is not a readiness signal until all work in that admission ends.
#[tokio::test]
async fn completed_receipt_follows_last_runner_and_admits_successor() {
    let service = service();
    let key = SessionKey::new("handoff");
    let owner = service.turns.try_admit(&key).expect("first owner");
    owner.start(1);
    let publication = service.turns.publish(&key, 1).expect("one publisher");
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let terminal = norte_code_wire::ServerEvent::new(
        1,
        Some(key.clone()),
        ServerEventKind::TurnFinished(norte_code_wire::TurnFinished {
            policy_stop: None,
            error: None,
            cancelled: false,
            turn: 1,
            phase: norte_code_wire::Phase::Idle,
            committed: true,
            output_schema_valid: None,
        }),
    );
    assert!(publication.after_release(&tx, terminal).await);
    drop(publication);
    assert!(matches!(
        rx.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    assert!(matches!(
        service.turns.try_admit(&key),
        Err(ServiceError::SessionBusy)
    ));
    drop(owner);
    assert!(matches!(
        rx.try_recv().expect("terminal").kind,
        ServerEventKind::TurnFinished(_)
    ));
    let _successor = service.turns.try_admit(&key).expect("ready, without retry");
}

#[tokio::test]
async fn shutdown_closes_waiters_and_drains_the_existing_owner() {
    let service = service();
    let key = SessionKey::new("drain");
    let owner = service.turns.admit(&key).await.expect("admit");
    let token = owner.cancellation();
    let shutdown = tokio::spawn({
        let service = Arc::clone(&service);
        async move { service.shutdown_turns().await }
    });
    token.cancelled().await;
    assert!(matches!(
        service.turns.admit(&key).await,
        Err(ServiceError::TurnGateClosed)
    ));
    assert!(!shutdown.is_finished());
    drop(owner);
    shutdown.await.expect("shutdown");
    service.shutdown_turns().await;
}

#[tokio::test]
async fn replacing_a_conversation_updates_both_directions_or_neither() {
    let service = service();
    let first = service.create_session(None).await.expect("session");
    let second = service.create_session(None).await.expect("session");
    let original = service.require_record(&first).expect("record").0;
    let occupied = service.require_record(&second).expect("record").0;
    assert!(
        service
            .sessions
            .replace_conversation(&first, original, occupied, |_| {})
            .is_err()
    );
    assert_eq!(service.session_key_for_engine_id(occupied), Some(second));
    let next = norte::SessionId::new();
    service
        .sessions
        .replace_conversation(&first, original, next, |_| {})
        .expect("rebind");
    assert!(service.session_key_for_engine_id(original).is_none());
    assert_eq!(service.session_key_for_engine_id(next), Some(first.clone()));
    assert!(service.sessions.remove_current(&first, original).is_none());
    assert_eq!(service.require_record(&first).expect("record").0, next);
}

#[tokio::test]
async fn retirement_blocks_preflight_and_reopens_after_an_abandoned_delete() {
    let service = service();
    let key = SessionKey::new("retiring");
    let owner = service.turns.admit(&key).await.expect("preflight");
    let lease = service.turns.retire(&key).expect("retire");
    assert!(owner.cancellation().is_cancelled());
    assert!(matches!(
        service.turns.try_admit(&key),
        Err(ServiceError::TurnGateClosed)
    ));
    drop(lease);
    assert!(matches!(
        service.turns.try_admit(&key),
        Err(ServiceError::SessionBusy)
    ));
    drop(owner);
    let mut lease = service.turns.retire(&key).expect("retry");
    lease.drain().await.expect("drained");
    lease.finish();
    assert!(!service.turns.busy(&key));
}

#[tokio::test]
async fn delayed_child_cancellation_only_signals_its_own_admission() {
    let (service, store) = persistent_service_with_config(config(), scripted_model()).await;
    let key = service.start_session(None).await.expect("session");
    let (receipt, events) = service
        .admit_turn(
            1_u64.into(),
            Some(key.clone()),
            Some("first".into()),
            Vec::new(),
            None,
            false,
        )
        .await
        .expect("start");
    let receipt = receipt.expect("a submitted input starts a turn");
    // Delay the consumer until another runner owns the gate, as with a slow child drain.
    let next = tokio::time::timeout(std::time::Duration::from_secs(5), service.turns.admit(&key))
        .await
        .expect("unread stream must not retain admission")
        .expect("successor");
    let rows = store.sessions().await.expect("terminal directory");
    let stats = rows
        .iter()
        .find(|row| row.key == key.as_str())
        .and_then(|row| row.stats.as_ref())
        .expect("committed stats");
    assert_eq!(stats.pending_terminal_turn, None);
    assert_eq!(stats.turn_boundaries.len(), 1);
    let live = next.start(2);
    assert!(!receipt.cancel());
    assert!(!next.cancellation().is_cancelled());
    drop(events);
    assert!(live.cancel());
    assert!(next.cancellation().is_cancelled());
}

#[tokio::test]
async fn observed_cancel_tracks_one_owner_not_a_session_or_an_ordinal() {
    use futures_util::FutureExt;

    let service = service();
    let key = SessionKey::new("observed");
    let window = || ObservedTurn(service.turns.windows.reserve().expect("window"));
    let first = service.turns.try_admit(&key).expect("first owner");
    let original = window();
    first.observe(original.0.clone());
    assert!(!service.request_observed_cancel(&key, &original));
    first.start(1);
    let next = window();
    assert!(!service.request_observed_cancel(&key, &next));
    assert!(!first.cancellation().is_cancelled());

    let mut queued = Box::pin(service.turns.admit(&key));
    assert!(queued.as_mut().now_or_never().is_none());
    assert!(service.request_observed_cancel(&key, &original));
    assert!(service.request_observed_cancel(&key, &original));
    assert!(first.cancellation().is_cancelled());
    assert!(
        !service
            .turns
            .cancel_observed(&key, &original.0)
            .expect("still running")
            .arm_watch()
    );
    assert!(original.next(None).now_or_never().is_none());
    let publisher = service.turns.publish(&key, 1).expect("publisher");
    assert!(publisher.cancelled);
    assert!(!service.request_observed_cancel(&key, &original));
    drop(first);
    assert!(queued.as_mut().now_or_never().is_none());
    drop(publisher);
    let successor = queued.await.expect("successor");
    successor.observe(next.0.clone());
    successor.start(1); // Deliberately reuse the ordinal, not the admission.
    assert!(!service.request_observed_cancel(&key, &original));
    assert!(!successor.cancellation().is_cancelled());
    assert!(service.request_observed_cancel(&key, &next));
    assert!(successor.cancellation().is_cancelled());
}

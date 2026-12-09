//! A cancelled turn's watchdog must never close a later turn.

use super::*;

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
    service.turns.set_active(key.clone(), 7);
    // Turn 8 began in the meantime.
    service.turns.set_active(key.clone(), 8);
    service
        .set_phase(&key, norte_code_wire::Phase::Running)
        .await;

    service.close_cancelled_turn(&key, 7).await;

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
    service.close_cancelled_turn(&key, 8).await;
    assert_eq!(service.active_turn(&key), None);
    assert_eq!(service.session_phase(&key), norte_code_wire::Phase::Idle);
}

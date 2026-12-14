//! Applied state is observable without a renderer, including in parked tabs.
use super::{
    Application, ClientEvent, DecodedEvent, ReceivedKind, SessionKey, TurnState, UiModel, apply,
    route, tracked,
};
use crate::ui;
use norte_code_wire::{
    Delta, ServerEvent, TurnPhaseName,
    events::{DeltaEvent, TurnPhase},
};
use terminalui::{Tree, node};

fn frame(key: &SessionKey, kind: ReceivedKind) -> Box<DecodedEvent> {
    let mut frame: DecodedEvent = ServerEvent {
        request_id: 0,
        session: Some(key.clone()),
        kind,
    }
    .into();
    frame.turn_id = Some(norte_code_wire::PublicTurnId::new("turn_1").unwrap());
    frame.seq = Some(3);
    Box::new(frame)
}

fn delta(key: &SessionKey, text: &str) -> Box<DecodedEvent> {
    frame(
        key,
        ReceivedKind::Delta(DeltaEvent {
            turn: Some(1),
            delta: Delta::Text {
                index: 0,
                text: text.into(),
            },
        }),
    )
}

fn phase(key: &SessionKey, phase: TurnPhaseName) -> Box<DecodedEvent> {
    frame(
        key,
        ReceivedKind::TurnPhase(TurnPhase {
            turn: Some(1),
            phase,
        }),
    )
}

fn start(model: &mut UiModel, tree: &mut Tree, key: &SessionKey) {
    let opening = phase(key, TurnPhaseName::Started);
    assert!(tracked(&opening, key));
    assert_eq!(
        apply(model, tree, key, opening, &mut None),
        Application::Applied { changed: true }
    );
    let active = model
        .registry
        .state(key)
        .unwrap()
        .active_turn
        .as_ref()
        .unwrap();
    assert_eq!(active.id, "turn_1");
}

fn transcript(tree: &Tree) -> &[ui::Item] {
    tree.find::<ui::Transcript>("stream").unwrap().items()
}

fn tree() -> Tree {
    Tree::new(node("stream", ui::Transcript::new()))
}

#[test]
fn focused_application_and_stale_rejection_keep_the_same_legacy_dirty_hint() {
    let mut model = UiModel::detached();
    let key = SessionKey::new("visible");
    model.focus_session(&key);
    let mut tree = tree();
    start(&mut model, &mut tree, &key);
    let current = delta(&key, "visible");
    assert!(tracked(&current, &key));
    assert_eq!(
        apply(&mut model, &mut tree, &key, current, &mut None),
        Application::Applied { changed: true }
    );
    model.session_mut().last_finished_turn = Some(1);
    assert_eq!(
        apply(&mut model, &mut tree, &key, delta(&key, "late"), &mut None),
        Application::Rejected
    );
    assert!(route(
        &mut model,
        &mut tree,
        &key,
        ClientEvent::Server(delta(&key, "still late")),
        &mut None
    ));
    assert!(
        matches!(transcript(&tree).last(), Some(ui::Item::Assistant { text, turn: Some(id) }) if text == "visible" && id.as_str() == "turn_1")
    );
}

#[test]
fn parked_text_is_stored_before_applied_even_if_it_does_not_require_redraw() {
    let mut model = UiModel::detached();
    let parked = SessionKey::new("parked");
    let visible = SessionKey::new("visible");
    model.focus_session(&parked);
    model.focus_session(&visible);
    let mut tree = tree();
    start(&mut model, &mut tree, &parked);
    assert_eq!(
        apply(
            &mut model,
            &mut tree,
            &parked,
            phase(&parked, TurnPhaseName::Responding),
            &mut None
        ),
        Application::Applied { changed: true }
    );
    assert_eq!(
        model.registry.state(&parked).unwrap().turn,
        TurnState::Streaming
    );
    assert_eq!(
        apply(
            &mut model,
            &mut tree,
            &parked,
            delta(&parked, "hidden"),
            &mut None
        ),
        Application::Applied { changed: false }
    );
    assert_eq!(model.registry.focused(), Some(&visible));
    assert!(transcript(&tree).is_empty());
    let snapshot = model
        .workspace
        .take(&parked)
        .expect("stored before returning");
    assert!(
        matches!(transcript(snapshot.transcript.as_ref().unwrap()).last(), Some(ui::Item::Assistant { text, turn: Some(id) }) if text == "hidden" && id.as_str() == "turn_1")
    );
}

#[test]
fn valid_queued_noop_is_not_a_stale_or_forgotten_delivery() {
    let mut model = UiModel::detached();
    let parked = SessionKey::new("parked");
    model.focus_session(&parked);
    model.focus_session(&SessionKey::new("visible"));
    let mut tree = tree();
    let queued = || phase(&parked, TurnPhaseName::Queued);
    assert!(tracked(&queued(), &parked));
    assert_eq!(
        apply(&mut model, &mut tree, &parked, queued(), &mut None),
        Application::Applied { changed: false }
    );
    model.registry.state_mut(&parked).last_finished_id = queued().turn_id;
    assert_eq!(
        apply(&mut model, &mut tree, &parked, queued(), &mut None),
        Application::Rejected
    );
    model.workspace.forget(&parked);
    model.forget_session(&parked);
    assert_eq!(
        apply(&mut model, &mut tree, &parked, queued(), &mut None),
        Application::Rejected
    );
    assert!(model.registry.state(&parked).is_none());
    assert!(model.workspace.is_empty());
}

#[test]
fn synthetic_or_unbound_events_are_not_application_receipts() {
    let mut model = UiModel::detached();
    let key = SessionKey::new("visible");
    model.focus_session(&key);
    let mut tree = tree();
    let mut item = delta(&key, "legacy");
    assert!(!tracked(&item, &SessionKey::new("other")));
    item.seq = None;
    assert!(!tracked(&item, &key));
    assert!(route(
        &mut model,
        &mut tree,
        &key,
        ClientEvent::Server(item),
        &mut None
    ));
    assert!(matches!(transcript(&tree), [ui::Item::Assistant { text, .. }] if text == "legacy"));
}

#[test]
fn unbound_turns_still_display_but_cannot_verify_their_text() {
    let mut model = UiModel::detached();
    let key = SessionKey::new("visible");
    model.focus_session(&key);
    let mut tree = tree();
    for (id, text) in [("turn_a", "a"), ("turn_b", "b")] {
        let mut item = delta(&key, text);
        item.turn_id = Some(norte_code_wire::PublicTurnId::new(id).unwrap());
        assert_eq!(
            apply(&mut model, &mut tree, &key, item, &mut None),
            Application::Unverified { changed: true }
        );
    }
    assert!(
        matches!(transcript(&tree), [ui::Item::Assistant { text, turn: None }] if text == "ab")
    );
    assert!(model.session().active_turn.is_none());
}

#[test]
fn unbound_phase_and_text_preserve_parked_invalidation() {
    let parked = SessionKey::new("parked");
    let visible = SessionKey::new("visible");
    let mut model = UiModel::detached();
    model.focus_session(&parked);
    model.focus_session(&visible);
    let mut tree = tree();
    start(&mut model, &mut tree, &visible);
    assert_eq!(
        apply(
            &mut model,
            &mut tree,
            &parked,
            phase(&parked, TurnPhaseName::Responding),
            &mut None
        ),
        Application::Unverified { changed: true }
    );
    assert_eq!(
        apply(
            &mut model,
            &mut tree,
            &parked,
            delta(&parked, "side"),
            &mut None
        ),
        Application::Unverified { changed: false }
    );
    assert_eq!(model.registry.focused(), Some(&visible));
    let snapshot = model.workspace.take(&parked).unwrap();
    assert!(
        matches!(transcript(snapshot.transcript.as_ref().unwrap()), [ui::Item::Assistant { text, turn: None }] if text == "side")
    );
}

#[test]
fn started_without_an_identity_cannot_certify_an_existing_turn() {
    let mut model = UiModel::detached();
    let key = SessionKey::new("visible");
    model.focus_session(&key);
    let mut tree = tree();
    start(&mut model, &mut tree, &key);
    let mut anonymous = phase(&key, TurnPhaseName::Started);
    anonymous.turn_id = None;
    assert_eq!(
        apply(&mut model, &mut tree, &key, anonymous, &mut None),
        Application::Unverified { changed: true }
    );
    let mut stale = delta(&key, "obsolete");
    stale.turn_id = Some(norte_code_wire::PublicTurnId::new("obsolete").unwrap());
    assert_eq!(
        apply(&mut model, &mut tree, &key, stale, &mut None),
        Application::Rejected
    );
}

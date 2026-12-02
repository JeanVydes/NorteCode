//! Actions act on the focused session and nothing else.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use norte_code_wire::SessionKey;

use super::handle_key;
use crate::ui;
use crate::ui_model::{TurnState, UiModel};
use terminalui::{Theme, Tree};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// A model and tree with two conversations open, the first one focused.
pub(crate) fn model_with_two_sessions() -> (UiModel, Tree) {
    let mut model = UiModel::detached();
    model.registry.focus(&SessionKey::new("first"));
    model.session_mut().title = Some("First".to_owned());
    model.session_mut().attachment = crate::ui_model::SessionAttachmentState::Attached;
    model.registry.focus(&SessionKey::new("second"));
    model.session_mut().title = Some("Second".to_owned());
    model.session_mut().attachment = crate::ui_model::SessionAttachmentState::Attached;
    model.focus_session(&SessionKey::new("first"));
    let mut tree = ui::build_tree(&model);
    ui::sync_views(&mut tree, &model);
    (model, tree)
}

#[test]
fn switching_sessions_requests_fresh_history_for_the_session_entered() {
    let (mut model, mut tree) = model_with_two_sessions();
    let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
    let mut commands = Some(sender);

    handle_key(
        &mut tree,
        KeyEvent::new(KeyCode::Char(']'), KeyModifiers::ALT),
        &mut commands,
        &mut None,
        &mut model,
        None,
    );

    assert_eq!(model.session().key.as_ref().unwrap().as_str(), "second");
    assert!(matches!(
        receiver.try_recv(),
        Ok(crate::client::UiCommand::FetchHistory(session)) if session.as_str() == "second"
    ));
}

#[test]
fn cancelling_a_turn_names_the_focused_session() {
    let (mut model, mut tree) = model_with_two_sessions();
    model.focus_session(&SessionKey::new("second"));
    model.session_mut().turn = TurnState::Thinking;
    model.session_mut().active_turn = Some(crate::ui_model::ActiveTurn {
        id: "turn_9".to_owned(),
    });

    let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
    let mut commands = Some(sender);
    handle_key(
        &mut tree,
        key(KeyCode::Esc),
        &mut commands,
        &mut None,
        &mut model,
        None,
    );

    match receiver.try_recv() {
        Ok(crate::client::UiCommand::CancelTurn { session, turn_id }) => {
            assert_eq!(session.as_str(), "second");
            assert_eq!(turn_id, "turn_9");
        }
        other => panic!("expected a cancel for the focused session, got {other:?}"),
    }
}

#[test]
fn the_other_session_keeps_its_turn_when_one_is_cancelled() {
    let (mut model, mut tree) = model_with_two_sessions();
    model.focus_session(&SessionKey::new("first"));
    model.session_mut().turn = TurnState::Streaming;
    model.focus_session(&SessionKey::new("second"));
    model.session_mut().turn = TurnState::Thinking;
    model.session_mut().active_turn = Some(crate::ui_model::ActiveTurn {
        id: "turn_2".to_owned(),
    });

    let (sender, _receiver) = tokio::sync::mpsc::channel(4);
    let mut commands = Some(sender);
    handle_key(
        &mut tree,
        key(KeyCode::Esc),
        &mut commands,
        &mut None,
        &mut model,
        None,
    );

    let first = model
        .session_state_of(&SessionKey::new("first"))
        .expect("first session");
    assert_eq!(
        first.turn,
        TurnState::Streaming,
        "cancelling one session must not stop the other"
    );
}

#[test]
fn both_open_sessions_get_a_tab_with_their_title() {
    let (_model, mut tree) = model_with_two_sessions();
    let area = ratatui::layout::Rect::new(0, 0, 100, 30);
    let text = crate::test_support::rendered_in(&mut tree, area, &Theme::default());
    assert!(text.contains("First"), "{text}");
    assert!(text.contains("Second"), "{text}");
}

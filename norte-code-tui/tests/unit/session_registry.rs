//! Sessions keep their own state while another one works.

use norte_code_wire::SessionKey;

use super::SessionRegistry;
use crate::ui_model::TurnState;

fn key(id: &str) -> SessionKey {
    SessionKey::new(id)
}

#[test]
fn focusing_a_new_session_creates_its_slot() {
    let mut registry = SessionRegistry::default();
    registry.focus(&key("a"));
    assert_eq!(registry.len(), 1);
    assert!(registry.holds(&key("a")));
    assert_eq!(registry.focused(), Some(&key("a")));
}

#[test]
fn two_sessions_keep_their_own_turn_state() {
    let mut registry = SessionRegistry::default();
    registry.focus(&key("a"));
    registry.focused_state_mut_or_insert().turn = TurnState::Thinking;

    registry.focus(&key("b"));
    registry.focused_state_mut_or_insert().turn = TurnState::Streaming;

    assert_eq!(
        registry.state(&key("a")).expect("a").turn,
        TurnState::Thinking
    );
    assert_eq!(
        registry.state(&key("b")).expect("b").turn,
        TurnState::Streaming
    );
    assert_eq!(registry.focused(), Some(&key("b")));
}

#[test]
fn unfocusing_keeps_the_state_around() {
    let mut registry = SessionRegistry::default();
    registry.focus(&key("a"));
    registry.unfocus();
    assert_eq!(registry.focused(), None);
    assert!(registry.holds(&key("a")));
}

#[test]
fn forgetting_the_focused_session_drops_the_focus() {
    let mut registry = SessionRegistry::default();
    registry.focus(&key("a"));
    registry.forget(&key("a"));
    assert_eq!(registry.focused(), None);
    assert!(!registry.holds(&key("a")));
    assert_eq!(registry.len(), 0);
}

#[test]
fn clearing_removes_every_session() {
    let mut registry = SessionRegistry::default();
    registry.focus(&key("a"));
    registry.focus(&key("b"));
    registry.clear();
    assert_eq!(registry.len(), 0);
    assert_eq!(registry.keys(), Vec::<&norte_code_wire::SessionKey>::new());
}

#[test]
fn transport_restart_revokes_authority_on_visible_and_parked_tabs_without_losing_state() {
    let mut registry = SessionRegistry::default();
    for id in ["a", "b"] {
        let state = registry.state_mut(&key(id));
        state.client_id = Some("old-connection".into());
        state.control_mode = Some(norte_code_wire::ControlRole::Controller);
        state.attachment = crate::ui_model::SessionAttachmentState::Attached;
        state.takeover_pending = true;
        state.title = Some(id.into());
    }
    assert!(registry.transport_lost());
    assert!(!registry.transport_lost());
    for id in ["a", "b"] {
        let state = registry.state(&key(id)).unwrap();
        assert!(state.client_id.is_none() && !state.takeover_pending && !state.can_write());
        assert_eq!(state.title.as_deref(), Some(id));
    }
}

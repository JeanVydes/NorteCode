//! Opening another session must not disturb the one already open.

use norte_code_wire::SessionKey;

use crate::ui_model::{TurnState, UiModel};

fn key(id: &str) -> SessionKey {
    SessionKey::new(id)
}

#[test]
fn a_second_session_does_not_erase_the_first_ones_turn() {
    let mut model = UiModel::detached();
    model.focus_session(&key("first"));
    model.session_mut().turn = TurnState::Streaming;
    model.session_mut().title = Some("First".to_owned());

    model.focus_session(&key("second"));
    assert_eq!(model.session().turn, TurnState::Idle);
    assert_eq!(model.session().title, None);

    model.focus_session(&key("first"));
    assert_eq!(model.session().turn, TurnState::Streaming);
    assert_eq!(model.session().title.as_deref(), Some("First"));
}

#[test]
fn each_open_session_gets_its_own_tab() {
    let mut model = UiModel::detached();
    model.focus_session(&key("a"));
    model.session_mut().title = Some("Alpha".to_owned());
    model.focus_session(&key("b"));
    model.session_mut().title = Some("Beta".to_owned());

    let tabs = model.open_session_tabs();
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs[0].title.as_deref(), Some("Alpha"));
    assert_eq!(tabs[1].title.as_deref(), Some("Beta"));
}

#[test]
fn a_session_waiting_for_the_reader_is_marked_as_such_in_its_tab() {
    let mut model = UiModel::detached();
    model.focus_session(&key("a"));
    model.session_mut().question = Some(crate::ui_model::PendingQuestion {
        question: "q1".to_owned(),
        prompt: "Which one?".to_owned(),
        options: Vec::new(),
        multiple: false,
    });

    let tabs = model.open_session_tabs();
    assert_eq!(tabs[0].status, crate::session_tab::TabStatus::Waiting);
}

#[test]
fn closing_a_session_leaves_the_others_open() {
    let mut model = UiModel::detached();
    model.focus_session(&key("a"));
    model.focus_session(&key("b"));

    model.forget_session(&key("a"));

    assert_eq!(model.open_session_tabs().len(), 1);
    assert_eq!(
        model.registry.focused(),
        Some(&key("b")),
        "closing another session must not steal the focus"
    );
}

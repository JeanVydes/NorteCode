use super::as_press;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

fn tab(kind: KeyEventKind) -> KeyEvent {
    KeyEvent::new_with_kind(KeyCode::Tab, KeyModifiers::NONE, kind)
}

#[test]
fn a_press_is_acted_on_as_is() {
    assert_eq!(
        as_press(tab(KeyEventKind::Press)),
        Some(tab(KeyEventKind::Press))
    );
}

#[test]
fn an_auto_repeat_keeps_the_intent_of_the_press() {
    assert_eq!(
        as_press(tab(KeyEventKind::Repeat)),
        Some(tab(KeyEventKind::Press))
    );
}

#[test]
fn a_release_carries_no_intent() {
    assert_eq!(as_press(tab(KeyEventKind::Release)), None);
}

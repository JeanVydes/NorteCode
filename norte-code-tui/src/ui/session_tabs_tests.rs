//! The strip shows one tab per open session and reports clicks.

use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use terminalui::{InputEvent, Theme, Tree, node};

use super::{SessionTabs, SessionTabsAction};
use crate::session_tab::{SessionTab, TabStatus};

fn tree(tabs: Vec<SessionTab>, selected: Option<&str>) -> Tree {
    let mut view = SessionTabs::new();
    view.set_tabs(tabs, selected.map(str::to_owned));
    let mut tree = Tree::new(node("session_tabs", view));
    let area = Rect::new(0, 0, 60, 1);
    let mut buffer = Buffer::empty(area);
    tree.render(area, &mut buffer, &Theme::default());
    tree
}

fn click(tree: &mut Tree, column: u16) {
    let event = InputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row: 0,
        modifiers: KeyModifiers::NONE,
    });
    let _ = tree.handle_event(&event);
}

fn tab(id: &str, title: &str, status: TabStatus) -> SessionTab {
    SessionTab::new(id.to_owned(), Some(title.to_owned()), status)
}

#[test]
fn clicking_a_tab_asks_to_focus_that_session() {
    let mut tree = tree(
        vec![
            tab("s1", "First", TabStatus::Idle),
            tab("s2", "Second", TabStatus::Working),
        ],
        Some("s1"),
    );
    // The second tab starts after the first: 1 glyph + 1 space + label + 1
    // space + close, plus one column of gap.
    click(&mut tree, 13);
    let action = tree
        .find_mut::<SessionTabs>("session_tabs")
        .and_then(SessionTabs::take_action);
    assert_eq!(action, Some(SessionTabsAction::Focus("s2".to_owned())));
}

#[test]
fn clicking_the_close_button_asks_to_close_instead_of_focusing() {
    let mut tree = tree(vec![tab("s1", "First", TabStatus::Idle)], Some("s1"));
    // "● First ×" is 9 cells wide; the close button is the last one.
    click(&mut tree, 8);
    let action = tree
        .find_mut::<SessionTabs>("session_tabs")
        .and_then(SessionTabs::take_action);
    assert_eq!(action, Some(SessionTabsAction::Close("s1".to_owned())));
}

#[test]
fn clicking_outside_the_strip_asks_for_nothing() {
    let mut tree = tree(vec![tab("s1", "First", TabStatus::Idle)], Some("s1"));
    click(&mut tree, 40);
    let action = tree
        .find_mut::<SessionTabs>("session_tabs")
        .and_then(SessionTabs::take_action);
    assert_eq!(action, None);
}

#[test]
fn every_status_draws_a_glyph_and_its_title() {
    let tabs = vec![
        tab("s1", "Idle one", TabStatus::Idle),
        tab("s2", "Working one", TabStatus::Working),
        tab("s3", "Waiting one", TabStatus::Waiting),
    ];
    let mut tree = tree(tabs, Some("s1"));
    let area = Rect::new(0, 0, 80, 1);
    let text = crate::test_support::rendered_in(&mut tree, area, &Theme::default());
    assert!(text.contains("Idle one"), "{text}");
    assert!(text.contains("Working one"), "{text}");
    assert!(text.contains("Waiting one"), "{text}");
    assert!(
        text.contains('×'),
        "every tab carries a close button: {text}"
    );
}

#[test]
fn an_empty_strip_draws_nothing() {
    let mut tree = tree(Vec::new(), None);
    let area = Rect::new(0, 0, 40, 1);
    let text = crate::test_support::rendered_in(&mut tree, area, &Theme::default());
    assert_eq!(text.trim(), "");
}

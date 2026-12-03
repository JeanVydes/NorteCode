//! A click on the strip must reach the app, not just the view.

use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use norte_code_wire::SessionKey;
use ratatui::layout::Rect;
use terminalui::{InputEvent, Theme};

use crate::app::input::drain_session_tabs;
use crate::ui;
use crate::ui_model::{DRAFT_TAB_ID, Tab, UiModel};

/// Build the frame and paint it once, so the strip knows its hit boxes.
fn painted(model: &UiModel) -> terminalui::Tree {
    let mut tree = ui::build_tree(model);
    ui::sync_views(&mut tree, model);
    let area = Rect::new(0, 0, 100, 30);
    let mut buffer = ratatui::buffer::Buffer::empty(area);
    tree.render(area, &mut buffer, &Theme::default());
    tree
}

fn click(tree: &mut terminalui::Tree, column: u16, row: u16) {
    let event = InputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    });
    let _ = tree.handle_event(&event);
}

fn composer_text(tree: &terminalui::Tree) -> String {
    tree.find::<ui::Composer>("composer")
        .map(ui::Composer::expanded_text)
        .unwrap_or_default()
}

#[test]
fn clicking_the_close_button_of_the_draft_clears_the_draft() {
    let mut model = UiModel::detached();
    let mut tree = painted(&model);
    tree.find_mut::<ui::Composer>("composer")
        .expect("composer")
        .insert_draft_text_for_test("half written");

    // The strip is the row under the header. "● New session ×" ends at column 14.
    click(&mut tree, 14, 1);
    drain_session_tabs(&mut tree, &mut model, None);

    assert_eq!(
        composer_text(&tree),
        "",
        "the × on the draft tab must discard what was written"
    );
}

#[test]
fn clicking_the_title_does_not_discard_the_draft() {
    let mut model = UiModel::detached();
    let mut tree = painted(&model);
    tree.find_mut::<ui::Composer>("composer")
        .expect("composer")
        .insert_draft_text_for_test("kept");

    click(&mut tree, 4, 1);
    drain_session_tabs(&mut tree, &mut model, None);

    assert_eq!(composer_text(&tree), "kept");
}

#[test]
fn clicking_a_session_tab_brings_that_session_forward() {
    let mut model = UiModel::detached();
    model.focus_session(&SessionKey::new("a"));
    model.session_mut().title = Some("Alpha".to_owned());
    model.focus_session(&SessionKey::new("b"));
    model.session_mut().title = Some("Beta".to_owned());
    model.focus_session(&SessionKey::new("a"));

    model.tab = Tab::Models;
    let mut tree = painted(&model);
    // Tabs are laid out left to right: "● Alpha ×" then a gap, then "● Beta ×".
    // Beta's label starts at column 11.
    click(&mut tree, 13, 1);
    drain_session_tabs(&mut tree, &mut model, None);

    assert_eq!(model.tab, Tab::Chat);
    assert_eq!(tree.focused_id(), Some("composer"));
    assert_eq!(
        model.registry.focused().map(SessionKey::as_str),
        Some("b"),
        "clicking a tab must focus that session"
    );
}

#[test]
fn closing_a_session_tab_forgets_it() {
    let mut model = UiModel::detached();
    model.focus_session(&SessionKey::new("a"));
    model.session_mut().title = Some("Alpha".to_owned());

    let mut tree = painted(&model);
    // One tab: "● Alpha ×" is 9 cells wide, so the close button is column 8.
    click(&mut tree, 8, 1);
    drain_session_tabs(&mut tree, &mut model, None);

    assert!(
        !model
            .registry
            .ordered()
            .iter()
            .any(|key| key.as_str() == "a"),
        "the closed session is gone"
    );
    assert_eq!(
        model.open_session_tabs().first().map(|tab| tab.id.as_str()),
        Some(DRAFT_TAB_ID),
        "the strip falls back to a fresh draft"
    );
}

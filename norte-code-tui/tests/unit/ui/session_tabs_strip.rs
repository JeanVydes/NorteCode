//! The strip is always there, even before any conversation exists.

use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use norte_code_wire::SessionKey;
use ratatui::layout::Rect;
use terminalui::{InputEvent, Theme};

use crate::ui;
use crate::ui_model::{DRAFT_TAB_ID, UiModel};

fn rendered(model: &UiModel) -> (terminalui::Tree, String) {
    let mut tree = ui::build_tree(model);
    ui::sync_views(&mut tree, model);
    let area = Rect::new(0, 0, 100, 30);
    let text = crate::test_support::rendered_in(&mut tree, area, &Theme::default());
    (tree, text)
}

#[test]
fn a_brand_new_interface_already_shows_a_tab() {
    let model = UiModel::detached();
    let (_tree, text) = rendered(&model);
    assert!(
        text.contains("New session"),
        "the draft tab should name itself: {text}"
    );
    assert!(text.contains('×'), "the draft tab is closable: {text}");
}

#[test]
fn the_draft_tab_reports_the_model_chosen_before_the_session_exists() {
    let mut model = UiModel::detached();
    model.session_mut().pending_model = Some(crate::client::NewSessionModel {
        provider: "codex".to_owned(),
        model: "gpt-6-luna".to_owned(),
    });
    let tabs = model.open_session_tabs();
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].id, DRAFT_TAB_ID);
    assert_eq!(tabs[0].title.as_deref(), Some("New · gpt-6-luna"));
}

#[test]
fn opening_sessions_replaces_the_draft_tab() {
    let mut model = UiModel::detached();
    assert_eq!(model.open_session_tabs().len(), 1);

    model.focus_session(&SessionKey::new("a"));
    model.session_mut().title = Some("Alpha".to_owned());
    let tabs = model.open_session_tabs();
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].title.as_deref(), Some("Alpha"));
    assert_ne!(tabs[0].id, DRAFT_TAB_ID);
}

#[test]
fn a_click_on_the_draft_tab_is_reported_with_its_close_button() {
    let model = UiModel::detached();
    let (mut tree, _) = rendered(&model);
    // The strip sits on the row right under the header.
    let row = 1;
    let width = u16::try_from("● New session ×".chars().count()).expect("label fits a u16");
    let close_column = width - 1;
    let event = InputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: close_column,
        row,
        modifiers: KeyModifiers::NONE,
    });
    let _ = tree.handle_event(&event);

    let action = tree
        .find_mut::<ui::SessionTabs>("session_tabs")
        .and_then(ui::SessionTabs::take_action);
    assert_eq!(
        action,
        Some(ui::SessionTabsAction::Close(DRAFT_TAB_ID.to_owned())),
        "the × on the draft tab must ask to close it"
    );
}

#[test]
fn a_click_on_the_draft_title_does_not_ask_to_close_it() {
    let model = UiModel::detached();
    let (mut tree, _) = rendered(&model);
    let event = InputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 4,
        row: 1,
        modifiers: KeyModifiers::NONE,
    });
    let _ = tree.handle_event(&event);

    let action = tree
        .find_mut::<ui::SessionTabs>("session_tabs")
        .and_then(ui::SessionTabs::take_action);
    assert_eq!(
        action,
        Some(ui::SessionTabsAction::Focus(DRAFT_TAB_ID.to_owned())),
        "clicking the label focuses the tab instead of closing it"
    );
}

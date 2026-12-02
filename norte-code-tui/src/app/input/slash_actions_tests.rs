use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use terminalui::InputEvent;

use super::slash_actions::{handle_slash_suggestion_key, sync_slash_suggestions};
use crate::ui;
use crate::ui_model::{Tab, UiModel};

#[test]
fn a_key_release_does_not_advance_slash_suggestions_twice() {
    let mut model = UiModel::detached();
    model.tab = Tab::Chat;
    let mut tree = ui::build_tree(&model);
    let slash = InputEvent::Key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    let _ = tree.handle_event(&slash);
    sync_slash_suggestions(&mut tree, &model);

    let press = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    assert!(handle_slash_suggestion_key(&mut tree, press, &model));
    let selected = tree
        .find::<ui::CommandSuggestions>("command_suggestions")
        .and_then(ui::CommandSuggestions::selected)
        .expect("selection after down press")
        .to_owned();

    let mut release = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    release.kind = KeyEventKind::Release;
    assert!(!handle_slash_suggestion_key(&mut tree, release, &model));
    assert_eq!(
        tree.find::<ui::CommandSuggestions>("command_suggestions")
            .and_then(ui::CommandSuggestions::selected),
        Some(selected.as_str())
    );
}

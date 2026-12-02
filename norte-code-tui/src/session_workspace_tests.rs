//! Moving between tabs must leave each conversation where it was.

use norte_code_wire::SessionKey;
use terminalui::Theme;

use crate::app::swap_session_workspace;
use crate::ui;
use crate::ui_model::UiModel;

fn key(id: &str) -> SessionKey {
    SessionKey::new(id)
}

#[test]
fn each_session_keeps_its_own_draft() {
    let mut model = UiModel::detached();
    model.focus_session(&key("a"));
    let mut tree = ui::build_tree(&model);
    ui::sync_views(&mut tree, &model);

    tree.find_mut::<ui::Composer>("composer")
        .expect("composer")
        .insert_draft_text_for_test("draft of a");

    model.focus_session(&key("b"));
    swap_session_workspace(&mut tree, &mut model, Some(&key("a")));
    let b = tree
        .find::<ui::Composer>("composer")
        .expect("composer")
        .expanded_text();
    assert_eq!(b, "", "a fresh session starts with an empty composer");

    model.focus_session(&key("a"));
    swap_session_workspace(&mut tree, &mut model, Some(&key("b")));
    let a = tree
        .find::<ui::Composer>("composer")
        .expect("composer")
        .expanded_text();
    assert_eq!(a, "draft of a", "the first session keeps its draft");
}

#[test]
fn a_closed_session_forgets_its_conversation() {
    let mut model = UiModel::detached();
    model.focus_session(&key("a"));
    let mut tree = ui::build_tree(&model);
    ui::sync_views(&mut tree, &model);

    model.workspace.put(
        &key("a"),
        crate::session_workspace::SessionSnapshot::default(),
    );
    assert!(!model.workspace.is_empty());

    model.forget_session(&key("a"));
    model.workspace.forget(&key("a"));
    assert!(model.workspace.is_empty());
}

#[test]
fn the_tree_still_renders_after_a_swap() {
    let mut model = UiModel::detached();
    model.focus_session(&key("a"));
    let mut tree = ui::build_tree(&model);
    ui::sync_views(&mut tree, &model);
    model.focus_session(&key("b"));
    swap_session_workspace(&mut tree, &mut model, Some(&key("a")));

    let area = ratatui::layout::Rect::new(0, 0, 100, 30);
    let text = crate::test_support::rendered_in(&mut tree, area, &Theme::default());
    assert!(
        text.chars().any(|ch| !ch.is_whitespace()),
        "the frame paints something after the swap"
    );
}

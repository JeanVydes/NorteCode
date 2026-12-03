//! Rendering behavior of the plan preview overlay.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use terminalui::{InputEvent, Tree};

use super::PlanOverlay;
use crate::theme::{ThemeChoice, ThemeKind};
use crate::ui::{build_tree, sync_views};
use crate::ui_model::UiModel;

fn press(tree: &mut Tree, code: KeyCode) {
    tree.handle_event(&InputEvent::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn overlay_text(content: &str) -> String {
    let model = UiModel::detached();
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    tree.find_mut::<PlanOverlay>("plan_overlay")
        .expect("overlay in tree")
        .open(norte_code_wire::PlanSummary {
            id: "plan-1".to_owned(),
            content: content.to_owned(),
            ..Default::default()
        });
    sync_views(&mut tree, &model);
    let area = Rect::new(0, 0, 80, 20);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &theme);
    (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn the_preview_numbers_markdown_lines_from_one() {
    let text = overlay_text("# Heading\n\nBody");

    assert!(text.contains("Heading"), "{text}");
    assert!(text.contains("Body"), "{text}");
    assert!(text.contains("   1  Heading"), "{text}");
    assert!(text.contains("   2  Body"), "{text}");
}

#[test]
fn the_preview_renders_inline_emphasis() {
    let text = overlay_text("Use **ID:** 42");

    assert!(text.contains("ID: 42"), "{text}");
    assert!(!text.contains("**"), "{text}");
}

#[test]
fn the_preview_repaints_when_the_theme_changes() {
    let mut model = UiModel::detached();
    let dark = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    tree.find_mut::<PlanOverlay>("plan_overlay")
        .expect("overlay in tree")
        .open(norte_code_wire::PlanSummary {
            id: "plan-1".to_owned(),
            content: "# Heading".to_owned(),
            ..Default::default()
        });
    sync_views(&mut tree, &model);
    let area = Rect::new(0, 0, 80, 20);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &dark);
    tree.tick(std::time::Duration::from_millis(200));

    model.preferences.theme = ThemeChoice::BuiltIn(ThemeKind::ByeRetina);
    let light = model.preferences.catalog.theme(&model.preferences.theme);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &light);

    let repainted = (0..area.height).any(|y| {
        (0..area.width).any(|x| {
            let cell = &buf[(x, y)];
            cell.symbol() == "H" && cell.fg == light.accent
        })
    });
    assert!(repainted);
}

#[test]
fn the_read_only_preview_keeps_its_options_inert() {
    let model = UiModel::detached();
    let mut tree = build_tree(&model);
    tree.find_mut::<PlanOverlay>("plan_overlay")
        .expect("overlay in tree")
        .open(norte_code_wire::PlanSummary {
            id: "plan-1".to_owned(),
            content: "# Plan".to_owned(),
            ..Default::default()
        });
    sync_views(&mut tree, &model);

    press(&mut tree, KeyCode::Right);
    press(&mut tree, KeyCode::Enter);

    let overlay = tree
        .find_mut::<PlanOverlay>("plan_overlay")
        .expect("overlay in tree");
    assert!(overlay.is_open());
}

#[test]
fn wheel_scrolls_inside_the_dialog_and_pages_are_bounded() {
    use std::fmt::Write as _;
    let model = UiModel::detached();
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    let mut content = String::new();
    for i in 0..100 {
        writeln!(content, "line {i}\n").unwrap();
    }
    tree.find_mut::<PlanOverlay>("plan_overlay")
        .unwrap()
        .open(norte_code_wire::PlanSummary {
            id: "plan-1".to_owned(),
            content,
            ..Default::default()
        });
    sync_views(&mut tree, &model);
    let area = Rect::new(0, 0, 80, 24);
    tree.render(area, &mut Buffer::empty(area), &theme);
    let wheel = |column, row| {
        InputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
    };
    tree.handle_event(&wheel(0, 0));
    assert_eq!(tree.find::<PlanOverlay>("plan_overlay").unwrap().scroll, 0);
    let body = tree.find::<PlanOverlay>("plan_overlay").unwrap().body;
    tree.handle_event(&wheel(body.x + 1, body.y));
    assert_eq!(tree.find::<PlanOverlay>("plan_overlay").unwrap().scroll, 3);
    press(&mut tree, KeyCode::PageDown);
    let page = u16::max(body.height.saturating_sub(1), 1);
    assert_eq!(
        tree.find::<PlanOverlay>("plan_overlay").unwrap().scroll,
        3 + page
    );
    for _ in 0..100 {
        press(&mut tree, KeyCode::PageUp);
    }
    assert_eq!(tree.find::<PlanOverlay>("plan_overlay").unwrap().scroll, 0);
}

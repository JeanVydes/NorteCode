//! The status strip is chat-only chrome.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::theme::{ThemeChoice, ThemeKind};
use crate::ui::{build_tree, sync_theme, sync_views};
use crate::ui_model::{Tab, UiModel};

fn render(tab: Tab) -> (Buffer, Rect) {
    let model = UiModel::detached();
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    let mut model = model;
    model.tab = tab;
    sync_views(&mut tree, &model);
    let area = Rect::new(0, 0, 100, 30);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &theme);
    (buf, area)
}

fn text(buf: &Buffer, area: Rect) -> String {
    (0..area.height)
        .flat_map(|y| (0..area.width).map(move |x| buf[(x, y)].symbol()))
        .collect()
}

fn focusable_ids(tab: Tab) -> Vec<String> {
    let model = UiModel::detached();
    let mut tree = build_tree(&model);
    let mut model = model;
    model.tab = tab;
    sync_views(&mut tree, &model);
    tree.focusable_ids()
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[test]
fn chat_shows_the_queue_and_tab_hint_without_a_reasoning_selector() {
    let (buf, area) = render(Tab::Chat);
    let painted = text(&buf, area);
    assert!(painted.contains("tabs"));
    let focusable = focusable_ids(Tab::Chat);
    assert!(!painted.contains("reasoning"));
    assert!(!focusable.iter().any(|id| id == "reasoning"));
    assert!(!focusable.iter().any(|id| id == "queue"));
}

#[test]
fn changing_the_theme_repaints_the_status_strip() {
    let mut model = UiModel::detached();
    model.tab = Tab::Chat;
    let dark = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    model.preferences.theme = ThemeChoice::BuiltIn(ThemeKind::ByeRetina);
    let light = model.preferences.catalog.theme(&model.preferences.theme);
    assert_ne!(dark, light);

    sync_theme(&mut tree, &model);
    sync_views(&mut tree, &model);
    let area = Rect::new(0, 0, 100, 30);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &light);

    let mut area = Rect::default();
    tree.visit(|node| {
        if node.id == "status" {
            area = node.area();
        }
    });
    let status = area;
    let repainted = (status.y..status.y + status.height)
        .any(|y| (status.x..status.x + status.width).any(|x| buf[(x, y)].fg == light.muted));
    assert!(repainted);
}

#[test]
fn other_tabs_hide_the_queue_and_tab_hint() {
    for tab in [Tab::Sessions, Tab::Models, Tab::Telemetry, Tab::Settings] {
        let (buf, area) = render(tab);
        let painted = text(&buf, area);
        assert!(!painted.contains("reasoning"));
        assert!(!painted.contains("tabs"));
        let focusable = focusable_ids(tab);
        assert!(!focusable.iter().any(|id| id == "reasoning"));
        assert!(!focusable.iter().any(|id| id == "queue"));
    }
}

#[test]
fn compact_observer_can_see_how_to_request_control() {
    let mut model = UiModel::detached();
    model.focus_session(&norte_code_wire::SessionKey::new("s"));
    model.session_mut().attachment = crate::ui_model::SessionAttachmentState::Attached;
    model.session_mut().control_mode = Some(norte_code_wire::ControlRole::Observer);
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    sync_views(&mut tree, &model);
    let area = Rect::new(0, 0, 36, 12);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &theme);
    let painted = text(&buf, area);
    assert!(painted.contains("Alt+C"), "{painted}");
    assert!(!model.session().can_write());
}

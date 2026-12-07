//! The header reports running jobs as a spinner next to the turn state.

use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use terminalui::InputEvent;

use super::Header;
use crate::ui::build_tree;
use crate::ui_model::{Tab, UiModel};

fn header_row(jobs: usize) -> (Buffer, Rect) {
    let model = UiModel::detached();
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    tree.find_mut::<Header>("header")
        .expect("header")
        .set_jobs(jobs);
    let area = Rect::new(0, 0, 160, 30);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &theme);
    (buf, area)
}

#[test]
fn running_jobs_add_activity_next_to_the_turn_state() {
    let (idle, area) = header_row(0);
    let (busy, _) = header_row(2);

    let changed: Vec<u16> = (0..area.width)
        .filter(|x| idle[(*x, 0)].symbol() != busy[(*x, 0)].symbol())
        .collect();
    assert!(!changed.is_empty(), "the spinner must paint something");
    assert!(
        changed.iter().all(|x| *x >= 100),
        "job activity belongs next to the state, not over the tabs"
    );
    let painted: String = changed.iter().map(|x| busy[(*x, 0)].symbol()).collect();
    assert!(painted.contains('2'));
}

#[test]
fn clicking_a_tab_requests_the_switch() {
    let model = UiModel::detached();
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    let area = Rect::new(0, 0, 160, 30);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &theme);

    let click = InputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 12,
        row: 0,
        modifiers: KeyModifiers::NONE,
    });
    tree.handle_event(&click);
    let header = tree.find_mut::<Header>("header").expect("header");
    assert_eq!(header.take_requested_tab(), Some(Tab::Sessions));
}

#[test]
fn many_jobs_are_capped_for_narrow_header_space() {
    let (busy, area) = header_row(150);
    let painted = (0..area.width)
        .map(|x| busy[(x, 0)].symbol())
        .collect::<String>();
    assert!(painted.contains("99+"));
}

#[test]
fn an_active_turn_wins_over_a_stale_idle_session_phase() {
    let model = UiModel::detached();
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    let header = tree.find_mut::<Header>("header").expect("header");
    header.turn = crate::ui_model::TurnState::Connecting;
    header.session_phase = Some(norte_code_wire::Phase::Idle);
    let area = Rect::new(0, 0, 160, 30);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &theme);

    let row = (0..area.width)
        .map(|x| buf[(x, 0)].symbol())
        .collect::<String>();
    assert!(row.contains("connecting"), "{row}");
    assert!(!row.contains("ready"), "{row}");
}

//! The rail renders its context gauge and compact button.

use crossterm::event::{Event, MouseEvent, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::{Rail, build_tree};
use crate::context::ContextUsage;
use crate::ui::RailPosition;
use crate::ui::copy::{TODO_COMPLETED, TODO_IN_PROGRESS, TODO_PENDING};
use crate::ui_model::UiModel;

fn rail_text(usage: ContextUsage) -> String {
    let mut model = UiModel::detached();
    model.session_mut().context = usage;
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    let area = Rect::new(0, 0, 100, 40);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &theme);
    let mut out = String::new();
    for y in 1..30 {
        for x in 0..28 {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

#[test]
fn the_rail_shows_context_usage_and_the_compact_button() {
    let text = rail_text(ContextUsage {
        used: 64,
        window: Some(128),
    });
    assert!(text.contains("CONTEXT"), "{text}");
    assert!(text.contains("64 / 128"), "{text}");
    assert!(text.contains("compact at 115"), "{text}");
    assert!(text.contains('█') || text.contains('░'), "{text}");
    assert!(text.contains("compact"), "{text}");
}

#[test]
fn a_session_without_a_window_marks_it_unknown() {
    let text = rail_text(ContextUsage::default());
    assert!(text.contains("0 / ?"), "{text}");
    assert!(text.contains("compact at ?"), "{text}");
}

#[test]
fn the_rail_shows_the_session_title_instead_of_its_id() {
    let model = UiModel::detached();
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    let rail = tree.find_mut::<Rail>("rail").expect("rail in tree");
    rail.set_session(Some("session-123".to_owned()));
    rail.set_title(Some("Login redirect fix".to_owned()));
    let area = Rect::new(0, 0, 100, 40);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &theme);

    let text = painted_text(&buf, area);
    assert!(text.contains("Login redirect fix"), "{text}");
    assert!(!text.contains("session-123"), "{text}");
}

#[test]
fn the_rail_marks_a_subagent_session() {
    let model = UiModel::detached();
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    let rail = tree.find_mut::<Rail>("rail").expect("rail in tree");
    rail.set_title(Some("Review child".to_owned()));
    rail.is_subagent = true;
    let area = Rect::new(0, 0, 100, 40);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &theme);

    let text = painted_text(&buf, area);
    assert!(text.contains("Review child"), "{text}");
    assert!(text.contains("subagent"), "{text}");
}

#[test]
fn the_rail_shows_the_active_thinking_and_queue_modes() {
    let model = UiModel::detached();
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    tree.find_mut::<Rail>("rail")
        .expect("rail in tree")
        .set_modes("xhigh".to_owned(), "interrupt".to_owned());
    let area = Rect::new(0, 0, 100, 40);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &theme);

    let text = painted_text(&buf, area);
    assert!(text.contains("thinking"), "{text}");
    assert!(text.contains("xhigh"), "{text}");
    assert!(text.contains("queue"), "{text}");
    assert!(text.contains("interrupt"), "{text}");
}

#[test]
fn the_rail_has_no_compact_button() {
    let model = UiModel::detached();
    let tree = build_tree(&model);
    assert!(!tree.focusable_ids().contains(&"compact"));
}

#[test]
fn arriving_plans_are_visible_and_keep_their_click_rows() {
    let mut model = UiModel::detached();
    model.session_mut().plans = vec![norte_code_wire::PlanSummary {
        id: "plan-1".to_owned(),
        title: Some("A plan".to_owned()),
        ..Default::default()
    }];
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    tree.find_mut::<Rail>("rail")
        .expect("rail in tree")
        .set_plans(model.session().plans.clone());
    let area = Rect::new(0, 0, 100, 20);

    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &theme);
    let text = painted_text(&buf, area);
    assert!(text.contains("PLANS"), "{text}");
    assert!(text.contains("A plan"), "{text}");

    let Some(row) = text.lines().position(|line| line.contains("A plan")) else {
        panic!("the plan row is not visible: {text}");
    };
    let row = u16::try_from(row).expect("the plan row fits the terminal");
    let _ = tree.handle_event(&mouse(
        MouseEventKind::Down(crossterm::event::MouseButton::Left),
        10,
        row,
    ));
    let rail = tree.find_mut::<Rail>("rail").expect("rail in tree");
    assert_eq!(rail.take_plan_request().as_deref(), Some("plan-1"));
}

#[test]
fn clicking_the_todos_section_requests_the_full_overlay() {
    use norte_code_wire::{TodoInfo, TodoStatus};

    let mut model = UiModel::detached();
    model.session_mut().todos = vec![TodoInfo {
        content: "finish feature".to_owned(),
        status: TodoStatus::InProgress,
    }];
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    tree.find_mut::<Rail>("rail")
        .expect("rail")
        .set_todos(model.session().todos.clone());
    let area = Rect::new(0, 0, 100, 24);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &theme);
    let text = painted_text(&buf, area);
    let row = u16::try_from(
        text.lines()
            .position(|line| line.contains("TODOS"))
            .expect("TODOS heading"),
    )
    .expect("row fits");

    let _ = tree.handle_event(&mouse(
        MouseEventKind::Down(crossterm::event::MouseButton::Left),
        6,
        row,
    ));
    assert!(
        tree.find_mut::<Rail>("rail")
            .expect("rail")
            .take_todos_request()
            .is_some()
    );
}

#[test]
fn the_rail_shows_todos_with_their_statuses() {
    use norte_code_wire::{TodoInfo, TodoStatus};

    let mut model = UiModel::detached();
    model.session_mut().todos = vec![
        TodoInfo {
            content: "first step".to_owned(),
            status: TodoStatus::Completed,
        },
        TodoInfo {
            content: "current step".to_owned(),
            status: TodoStatus::InProgress,
        },
        TodoInfo {
            content: "next step".to_owned(),
            status: TodoStatus::Pending,
        },
    ];
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    tree.find_mut::<Rail>("rail")
        .expect("rail in tree")
        .set_todos(model.session().todos.clone());
    let area = Rect::new(0, 0, 100, 24);

    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &theme);
    let text = painted_text(&buf, area);
    assert!(text.contains("TODOS"), "{text}");
    assert!(text.contains("first step"), "{text}");
    assert!(text.contains("current step"), "{text}");
    assert!(text.contains("next step"), "{text}");
    assert!(text.contains(TODO_COMPLETED), "{text}");
    assert!(text.contains(TODO_IN_PROGRESS), "{text}");
    assert!(text.contains(TODO_PENDING), "{text}");
}

#[test]
fn plugin_progress_fits_inside_the_rail() {
    use norte_code_wire::plugin_widgets::{Widget, WidgetId, WidgetKey, WidgetUpdate, WidgetView};

    let model = UiModel::detached();
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    tree.find_mut::<Rail>("rail")
        .unwrap()
        .set_plugin_views(&[WidgetUpdate {
            key: WidgetKey {
                plugin: "codex".to_owned(),
                widget: WidgetId::new("usage"),
            },
            view: WidgetView {
                title: Some("CODEX USAGE".to_owned()),
                content: vec![
                    Widget::Progress {
                        label: "5h left".to_owned(),
                        percent: 72,
                        resets_at: None,
                    },
                    Widget::Progress {
                        label: "Week left".to_owned(),
                        percent: 35,
                        resets_at: None,
                    },
                ],
            },
        }]);
    let area = Rect::new(0, 0, 100, 40);
    let mut buf = Buffer::empty(area);
    tree.render(area, &mut buf, &theme);
    let text = painted_text(&buf, area);
    assert!(text.contains("CODEX USAGE"), "{text}");
    assert!(text.contains("5h left 72%"), "{text}");
    assert!(text.contains("Week left 35%"), "{text}");
    let colored: Vec<_> = buf
        .content
        .iter()
        .enumerate()
        .filter(|(_, cell)| cell.bg == theme.primary && cell.fg == theme.primary)
        .collect();
    assert_ne!(colored, []);
    assert!(
        colored
            .iter()
            .all(|(offset, _)| offset % usize::from(area.width) < 26),
        "{text}"
    );
}

fn mouse(kind: MouseEventKind, column: u16, row: u16) -> terminalui::InputEvent {
    terminalui::InputEvent::from(Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: crossterm::event::KeyModifiers::NONE,
    }))
}

fn painted_text(buf: &Buffer, area: Rect) -> String {
    (area.y..area.bottom())
        .map(|y| {
            (area.x..area.x.saturating_add(28).min(area.right()))
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn rail_labels_round_trip_through_the_enum() {
    for position in [
        RailPosition::Hide,
        RailPosition::Left,
        RailPosition::Right,
        RailPosition::Top,
        RailPosition::Bottom,
    ] {
        assert_eq!(RailPosition::from_label(position.label()), Some(position));
    }
    assert_eq!(RailPosition::from_label("center"), None);
}

#[test]
fn hiding_the_rail_removes_its_ink_and_compact_focus_slot() {
    let mut model = UiModel::detached();
    model.preferences.rail_position = RailPosition::Hide;
    let theme = model.preferences.catalog.theme(&model.preferences.theme);
    let mut tree = build_tree(&model);
    let area = Rect::new(0, 0, 100, 40);
    assert_eq!(tree.focused_id(), Some("composer"));
    let painted = crate::test_support::rendered_in(&mut tree, area, &theme);
    assert!(!painted.contains("CONTEXT"), "the hidden rail still drew");
    assert!(!tree.focusable_ids().contains(&"compact"));
}

/// One subagent row, as the rail's section lists it.
fn subagent(index: usize, state: norte_code_wire::ChildState) -> crate::session_state::SubagentRow {
    crate::session_state::SubagentRow {
        session: format!("child-{index:04}-abcdef"),
        agent: Some("explorer".to_owned()),
        title: Some(format!("task {index}")),
        state,
        phase: None,
    }
}

#[test]
fn the_subagent_section_lists_agent_name_and_title() {
    let mut rail = Rail::detached();
    rail.set_subagents(vec![subagent(0, norte_code_wire::ChildState::Running)]);
    let theme = terminalui::Theme::default();
    let area = Rect::new(0, 0, 26, 40);
    let mut tree = terminalui::Tree::new(terminalui::node("rail", rail));
    let mut buffer = Buffer::empty(area);
    tree.render(area, &mut buffer, &theme);
    let mut painted = String::new();
    for y in 0..area.height {
        for x in 0..area.width {
            painted.push_str(buffer[(x, y)].symbol());
        }
    }
    assert!(painted.contains("SUBAGENTS"), "{painted}");
    assert!(painted.contains("◐ explorer · task 0"), "{painted}");
}

#[test]
fn every_subagent_is_kept_when_the_rail_is_too_short_to_show_them() {
    let mut rail = Rail::detached();
    rail.set_subagents(
        (0..20)
            .map(|index| subagent(index, norte_code_wire::ChildState::Idle))
            .collect(),
    );
    assert_eq!(
        rail.subagents().len(),
        20,
        "the rows scroll, none is dropped"
    );
}

#[test]
fn a_long_subagent_title_stays_inside_the_rail_box() {
    let mut rail = Rail::detached();
    rail.set_subagents(vec![crate::session_state::SubagentRow {
        session: "child-0001-abcdef".to_owned(),
        agent: Some("explorer".to_owned()),
        title: Some("x".repeat(200)),
        state: norte_code_wire::ChildState::Running,
        phase: None,
    }]);
    let theme = terminalui::Theme::default();
    let area = Rect::new(0, 0, 26, 20);
    let mut tree = terminalui::Tree::new(terminalui::node("rail", rail));
    let mut buffer = Buffer::empty(area);
    tree.render(area, &mut buffer, &theme);
    for y in 1..area.height - 1 {
        assert_eq!(
            buffer[(area.width - 1, y)].symbol(),
            "│",
            "the right border survives row {y}"
        );
    }
}

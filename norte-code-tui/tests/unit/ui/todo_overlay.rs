use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use terminalui::{InputEvent, Theme, Tree, node};

use super::TodoOverlay;

#[test]
fn overlay_lists_each_todo_with_its_full_state_and_closes_on_escape() {
    use norte_code_wire::{TodoInfo, TodoStatus};

    let mut overlay = TodoOverlay::default();
    overlay.open(vec![
        TodoInfo {
            content: "completed first task".to_owned(),
            status: TodoStatus::Completed,
        },
        TodoInfo {
            content: "currently working task".to_owned(),
            status: TodoStatus::InProgress,
        },
        TodoInfo {
            content: "waiting next task".to_owned(),
            status: TodoStatus::Pending,
        },
    ]);
    let mut tree = Tree::new(node("todos", overlay));
    let area = Rect::new(0, 0, 80, 20);
    let mut buffer = Buffer::empty(area);
    tree.render(area, &mut buffer, &Theme::default());
    let text = (0..area.height)
        .map(|row| {
            (0..area.width)
                .map(|column| buffer[(column, row)].symbol())
                .collect::<String>()
        })
        .collect::<String>();

    assert!(text.contains("completed first task"), "{text}");
    assert!(text.contains("[completed]"), "{text}");
    assert!(text.contains("currently working task"), "{text}");
    assert!(text.contains("[in progress]"), "{text}");
    assert!(text.contains("waiting next task"), "{text}");
    assert!(text.contains("[pending]"), "{text}");

    let outcome = tree.handle_event(&InputEvent::Key(KeyEvent::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    )));
    assert!(outcome.is_consumed());
    assert!(!tree.find::<TodoOverlay>("todos").unwrap().is_open());
}

#[test]
fn end_stops_at_the_last_wrapped_task_and_resize_reclamps() {
    let mut overlay = TodoOverlay::default();
    overlay.open(
        (0..12)
            .map(|i| norte_code_wire::TodoInfo {
                status: norte_code_wire::TodoStatus::Pending,
                content: format!("Task {i}: 中 wide words and wrapped text"),
            })
            .collect(),
    );
    let mut tree = Tree::new(node("todos", overlay));
    let small = Rect::new(2, 3, 32, 12);
    let mut buf = Buffer::empty(small);
    tree.render(small, &mut buf, &Theme::default());
    for code in [KeyCode::End, KeyCode::PageDown, KeyCode::Down] {
        tree.handle_event(&InputEvent::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    }
    tree.render(small, &mut buf, &Theme::default());
    let page = tree.find::<TodoOverlay>("todos").unwrap();
    assert!(page.max_scroll > 0);
    assert_eq!(page.scroll, page.max_scroll);
    let large = Rect::new(0, 0, 90, 45);
    tree.render(large, &mut Buffer::empty(large), &Theme::default());
    assert_eq!(tree.find::<TodoOverlay>("todos").unwrap().scroll, 0);
}

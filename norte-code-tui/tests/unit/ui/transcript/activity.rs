use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use terminalui::{Theme, Tree, node};

use super::{Item, Transcript, buffer_text};
use crate::ui::transcript::{Pos, Selection, ToolState};

fn failed_tool_activity() -> Tree {
    let mut transcript = Transcript::new();
    transcript.set_tool_preferences(false, true);
    transcript.push(Item::Tool {
        call_id: "edit-1".into(),
        name: "edit".into(),
        target: Some("src/main.rs".into()),
        state: ToolState::Running,
        expanded: false,
        meta: None,
        diff: None,
        output: None,
        error: None,
        console: None,
    });
    transcript.finish_tool(
        "edit-1",
        norte_code_wire::ToolStatus::Error,
        None,
        Some("file not found"),
    );
    transcript.finish_activity();
    Tree::new(node("stream", transcript))
}

#[test]
fn a_failed_tool_is_visible_from_the_collapsed_activity_summary() {
    let mut tree = failed_tool_activity();
    let theme = Theme::default();
    let area = Rect::new(0, 0, 48, 8);
    let mut buffer = Buffer::empty(area);
    tree.render(area, &mut buffer, &theme);
    assert!(buffer_text(&buffer, area).contains("1 tool call · failed"));
    assert_eq!(buffer[(2, 0)].fg, theme.destructive);
}

#[test]
fn copying_expanded_activity_includes_its_tool_output_but_not_the_group_header() {
    let mut tree = failed_tool_activity();
    let theme = Theme::default();
    let area = Rect::new(0, 0, 48, 8);
    let mut buffer = Buffer::empty(area);
    tree.render(area, &mut buffer, &theme);
    let transcript = tree.find_mut::<Transcript>("stream").unwrap();
    assert!(transcript.toggle_tool_at(0));
    assert!(transcript.toggle_tool_at(1));

    let mut buffer = Buffer::empty(area);
    tree.render(area, &mut buffer, &theme);
    let transcript = tree.find::<Transcript>("stream").unwrap();
    let copied = transcript
        .selection_text(Selection {
            anchor: Pos { row: 0, col: 0 },
            cur: Pos { row: 6, col: 46 },
        })
        .unwrap();
    assert!(copied.contains("file not found"));
    assert!(!copied.contains("1 tool call"));
}

#[test]
fn a_narrow_activity_marker_stays_inside_the_transcript() {
    let mut tree = failed_tool_activity();
    let area = Rect::new(0, 0, 4, 6);
    let mut buffer = Buffer::empty(area);
    buffer[(3, 0)].set_symbol("|");
    tree.render(area, &mut buffer, &Theme::default());
    assert_eq!(buffer[(2, 0)].symbol(), "+");
    assert_eq!(buffer[(3, 0)].symbol(), "|");
}

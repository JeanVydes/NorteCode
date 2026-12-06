//! Tool row regressions: header cell budgets, preserved output, shared height.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use terminalui::components::console::Console;
use terminalui::{Theme, Tree, node};
use unicode_width::UnicodeWidthStr;

use super::super::{Item, Transcript};
use crate::diff::{self, DiffMode, EditArgs};
use crate::ui::transcript::ToolState;

/// A tool row with everything unset, so each test names only what it needs.
fn tool(name: &str) -> Item {
    Item::Tool {
        call_id: "call-1".into(),
        name: name.into(),
        target: None,
        state: ToolState::Done,
        expanded: false,
        meta: None,
        diff: None,
        output: None,
        error: None,
        console: None,
    }
}

/// Push a tool row with the fields `update` sets. `push` takes the expansion
/// from the transcript preference, so the preference is set here too.
fn with_tool(
    transcript: &mut Transcript,
    name: &str,
    expanded: bool,
    update: impl FnOnce(&mut Item),
) {
    transcript.set_tool_preferences(expanded, false);
    let mut item = tool(name);
    update(&mut item);
    transcript.push(item);
}

fn render(transcript: Transcript, width: u16, height: u16) -> Vec<String> {
    let area = Rect::new(0, 0, width, height);
    let mut tree = Tree::new(node("stream", transcript));
    let mut buffer = Buffer::empty(area);
    tree.render(area, &mut buffer, &Theme::default());
    (0..height)
        .map(|y| {
            // The second cell of a wide glyph carries no symbol; skipping it
            // keeps the text readable and its width honest.
            (0..width)
                .filter_map(|x| buffer[(x, y)].symbol().chars().next())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

/// The tool's own header line, wherever bottom-pinning placed it.
fn header(lines: &[String]) -> &str {
    lines
        .iter()
        .find(|line| line.contains('✓') || line.contains('!') || line.contains('⠋'))
        .map(String::as_str)
        .unwrap_or_default()
}

#[test]
fn a_narrow_header_keeps_the_marker_inside_the_row() {
    let mut transcript = Transcript::new();
    with_tool(&mut transcript, "a-very-long-tool-name", false, |item| {
        if let Item::Tool {
            target,
            meta,
            output,
            ..
        } = item
        {
            *target = Some("src/main.rs".into());
            *meta = Some("+1".into());
            *output = Some("body".into());
        }
    });
    let lines = render(transcript, 14, 4);
    let header = header(&lines);
    assert!(header.contains("[+]"), "marker lost: {header:?}");
    assert!(header.width() <= 14, "header bled: {header:?}");
}

#[test]
fn a_wide_unicode_name_stays_left_of_the_meta_column() {
    let mut transcript = Transcript::new();
    with_tool(&mut transcript, "读取文件", false, |item| {
        if let Item::Tool {
            target,
            meta,
            output,
            ..
        } = item
        {
            *target = Some("src/main.rs".into());
            *meta = Some("+41 −12".into());
            *output = Some("body".into());
        }
    });
    let lines = render(transcript, 40, 6);
    let header = header(&lines);
    // The buffer leaves a blank cell after each wide glyph, so the name is
    // located by its first and last characters rather than as one run.
    let name_start = header
        .find('读')
        .unwrap_or_else(|| panic!("name painted: {header:?}"));
    let name_end = header
        .find('件')
        .unwrap_or_else(|| panic!("name painted: {header:?}"));
    let meta = header.find("+41").expect("meta painted");
    assert!(
        name_start < name_end && name_end < meta,
        "meta overwrote the name: {header:?}"
    );
    assert!(header.contains("[+]"), "marker lost: {header:?}");
}

#[test]
fn a_meta_too_wide_for_the_row_never_overwrites_the_marker() {
    let mut transcript = Transcript::new();
    with_tool(&mut transcript, "read", false, |item| {
        if let Item::Tool { meta, output, .. } = item {
            *meta = Some("+123456789 −123456789".into());
            *output = Some("body".into());
        }
    });
    let lines = render(transcript, 20, 4);
    let header = header(&lines);
    assert!(header.ends_with("[+]"), "marker overwritten: {header:?}");
    assert!(header.width() <= 20, "header bled: {header:?}");
}

#[test]
fn a_target_and_a_meta_column_coexist() {
    let mut transcript = Transcript::new();
    with_tool(&mut transcript, "edit", false, |item| {
        if let Item::Tool {
            target,
            meta,
            output,
            ..
        } = item
        {
            *target = Some("src/lib.rs".into());
            *meta = Some("+2 −1".into());
            *output = Some("body".into());
        }
    });
    let lines = render(transcript, 50, 4);
    let header = header(&lines);
    assert!(header.contains("edit"), "{header:?}");
    assert!(header.contains("src/lib.rs"), "{lines:?}");
    assert!(header.contains("+2"), "{header:?}");
    assert!(header.contains("[+]"), "{header:?}");
}

#[test]
fn a_tool_without_a_body_shows_no_expansion_affordance() {
    let mut transcript = Transcript::new();
    with_tool(&mut transcript, "read", false, |_| {});
    let lines = render(transcript, 40, 4);
    let header = header(&lines);
    assert!(!header.contains("[+]"), "{header:?}");
    assert!(!header.contains("[-]"), "{header:?}");
}

#[test]
fn expanded_output_keeps_indentation_spaces_and_tabs() {
    let output = "fn main() {\n    let x = 1;\n\tif x > 0 {\n        done();\n\t}\n}";
    let mut transcript = Transcript::new();
    with_tool(&mut transcript, "read", true, |item| {
        if let Item::Tool { output: text, .. } = item {
            *text = Some(output.into());
        }
    });
    let text = render(transcript, 60, 14).join("\n");
    assert!(text.contains("    let x = 1;"), "indent lost: {text}");
    assert!(text.contains("        done();"), "indent lost: {text}");
    assert!(text.contains("    if x > 0 {"), "tab not expanded: {text}");
}

#[test]
fn measured_height_matches_every_painted_output_row() {
    let output: String = (0..9)
        .map(|index| format!("row {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut transcript = Transcript::new();
    with_tool(&mut transcript, "read", true, |item| {
        if let Item::Tool { output: text, .. } = item {
            *text = Some(output.clone());
        }
    });
    transcript.compute_heights(60, Theme::default());
    assert_eq!(transcript.heights, [11], "header + 9 rows + gap");
    let text = render(transcript, 60, 20).join("\n");
    for line in output.lines() {
        assert!(text.contains(line), "{line} missing from {text}");
    }
}

#[test]
fn a_failed_tool_shows_both_its_output_and_its_error() {
    let mut transcript = Transcript::new();
    with_tool(&mut transcript, "shell", true, |item| {
        if let Item::Tool {
            state,
            output,
            error,
            ..
        } = item
        {
            *state = ToolState::Failed;
            *output = Some("partial stdout".into());
            *error = Some("command failed".into());
        }
    });
    let text = render(transcript, 60, 14).join("\n");
    assert!(text.contains("partial stdout"), "{text}");
    assert!(text.contains("command failed"), "{text}");
}

#[test]
fn a_failed_edit_keeps_its_diff_and_its_error() {
    let edit = EditArgs {
        path: Some("src/main.rs".into()),
        edits: None,
        old_string: Some("let x = 1;".into()),
        new_string: Some("let x = 2;".into()),
    };
    let diff = diff::preview(None, &edit).expect("diff");
    let mut transcript = Transcript::new();
    with_tool(&mut transcript, "edit", true, |item| {
        if let Item::Tool {
            target,
            state,
            diff: preview,
            error,
            ..
        } = item
        {
            *target = Some("src/main.rs".into());
            *state = ToolState::Failed;
            *preview = Some(diff);
            *error = Some("edit failed: no match".into());
        }
    });
    transcript.set_diff_mode(DiffMode::Unified);
    let text = render(transcript, 60, 20).join("\n");
    assert!(text.contains("edit failed: no match"), "{text}");
    assert!(text.contains("let x = 2;"), "diff masked by error: {text}");
}

#[test]
fn an_expanded_shell_row_shows_the_whole_wrapped_script_without_output() {
    let script = "set -e\nfor file in src/*.rs; do\n    echo \"$file\"\ndone";
    let mut transcript = Transcript::new();
    with_tool(&mut transcript, "shell", true, |item| {
        if let Item::Tool {
            target, console, ..
        } = item
        {
            *target = Some("set -e".into());
            *console = Some(Box::new(Console::new(script)));
        }
    });
    let text = render(transcript, 50, 20).join("\n");
    assert!(text.contains("$ set -e"), "{text}");
    assert!(text.contains("    echo \"$file\""), "{text}");
    assert!(text.contains("done"), "{text}");
}

#[test]
fn a_collapsed_shell_row_reserves_no_body_rows() {
    let script = "echo one\necho two";
    let mut collapsed = Transcript::new();
    with_tool(&mut collapsed, "shell", false, |item| {
        if let Item::Tool { console, .. } = item {
            *console = Some(Box::new(Console::new(script).with_output_visible(false)));
        }
    });
    let mut expanded = Transcript::new();
    with_tool(&mut expanded, "shell", true, |item| {
        if let Item::Tool { console, .. } = item {
            *console = Some(Box::new(Console::new(script).with_output_visible(false)));
        }
    });
    let height = |transcript: &Transcript| {
        Transcript::item_height(
            transcript.items.first().expect("row"),
            60,
            DiffMode::Unified,
            None,
        )
    };
    let script_rows = u16::try_from(
        crate::ui::transcript::tool::wrap_preserving(&format!("$ {script}"), 56).len(),
    )
    .expect("rows");
    assert_eq!(height(&expanded) - height(&collapsed), script_rows);
}

#[test]
fn a_running_tool_offers_the_background_key_and_a_finished_one_does_not() {
    let mut running = Transcript::new();
    with_tool(&mut running, "shell", false, |item| {
        if let Item::Tool { state, .. } = item {
            *state = ToolState::Running;
        }
    });
    let rows = render(running, 60, 6);
    assert!(rows[0].contains("^G background"), "{rows:?}");

    // Once the call answered, the key can no longer reach it.
    let mut detached = Transcript::new();
    with_tool(&mut detached, "shell", false, |item| {
        if let Item::Tool { state, .. } = item {
            *state = ToolState::Detached;
        }
    });
    let rows = render(detached, 60, 6);
    assert!(!rows[0].contains("^G"), "{rows:?}");
}

#[test]
fn a_narrow_running_tool_keeps_its_name_before_the_hint() {
    let mut running = Transcript::new();
    with_tool(&mut running, "shell", false, |item| {
        if let Item::Tool { state, .. } = item {
            *state = ToolState::Running;
        }
    });
    let rows = render(running, 12, 4);
    assert!(rows[0].contains("shell"), "{rows:?}");
}

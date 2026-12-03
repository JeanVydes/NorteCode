//! Edit diff previews: context from the source, layout metadata and the
//! fallback when a replacement cannot be located.

use super::{DiffMode, EditArgs, LineKind, preview};

fn args(json: serde_json::Value) -> EditArgs {
    serde_json::from_value(json).expect("edit args")
}

fn texts(diff: &super::Diff) -> Vec<String> {
    diff.lines
        .iter()
        .map(|line| match line.kind {
            LineKind::Context => format!(" {}", line.text),
            LineKind::Removed => format!("-{}", line.text),
            LineKind::Added => format!("+{}", line.text),
            LineKind::Marker => line.text.clone(),
        })
        .collect()
}

#[test]
fn an_edits_array_becomes_a_diff() {
    let arguments = args(serde_json::json!({
        "edits": [
            { "search": "one\ntwo", "replace": "ONE" },
            { "search": "three", "replace": "THREE\nfour" }
        ]
    }));
    let diff = preview(None, &arguments).expect("diff");
    assert_eq!(diff.lines[0].text, "one");
    assert_eq!(diff.lines[1].text, "two");
    assert_eq!(diff.lines.last().expect("line").text, "four");
}

#[test]
fn a_direct_pair_becomes_a_diff() {
    let arguments = args(serde_json::json!({ "old_string": "before", "new_string": "after" }));
    let diff = preview(None, &arguments).expect("diff");
    assert_eq!(diff.lines[0].kind, LineKind::Removed);
    assert_eq!(diff.lines[0].text, "before");
    assert_eq!(diff.lines[1].kind, LineKind::Added);
    assert_eq!(diff.lines[1].text, "after");
}

#[test]
fn source_adds_surrounding_context_and_real_numbers() {
    let source = "first\nsecond\nold line\nfourth\nfifth\n";
    let arguments = args(serde_json::json!({
        "edits": [{ "search": "old line", "replace": "new line" }]
    }));
    let diff = preview(Some(source), &arguments).expect("diff");
    assert_eq!(
        texts(&diff),
        vec![
            " first",
            " second",
            "-old line",
            "+new line",
            " fourth",
            " fifth"
        ]
    );
    let removed = diff
        .lines
        .iter()
        .find(|line| line.kind == LineKind::Removed)
        .unwrap();
    assert_eq!(removed.old_number, Some(3));
    let added = diff
        .lines
        .iter()
        .find(|line| line.kind == LineKind::Added)
        .unwrap();
    assert_eq!(added.new_number, Some(3));
}

#[test]
fn a_very_large_edit_is_truncated() {
    let search = "old\n".repeat(500);
    let replace = "new\n".repeat(500);
    let arguments = args(serde_json::json!({
        "old_string": search,
        "new_string": replace
    }));

    let diff = preview(None, &arguments).expect("diff");

    assert_eq!(diff.lines.len(), 400);
    // 500 removed plus 500 added rows are cut at the budget, and the last row
    // says so.
    assert_eq!(diff.lines.last().expect("marker").kind, LineKind::Marker);
}

#[test]
fn no_edit_payload_means_no_diff() {
    let arguments = args(serde_json::json!({ "path": "x" }));
    assert_eq!(preview(None, &arguments), None);
}

#[test]
fn the_layout_changes_the_row_count() {
    let arguments = args(serde_json::json!({
        "old_string": "a\nb\n",
        "new_string": "c\n"
    }));
    let diff = preview(None, &arguments).expect("diff");
    assert_eq!(diff.rows(DiffMode::Unified), diff.lines.len());
    assert_eq!(
        diff.rows(DiffMode::Split),
        2,
        "two removed paired with one added"
    );
}

#[test]
fn diff_labels_round_trip_through_the_enum() {
    for mode in [DiffMode::Unified, DiffMode::Split] {
        assert_eq!(DiffMode::from_label(mode.label()), Some(mode));
    }
    assert_eq!(DiffMode::from_label("side-by-side"), None);
}

#[test]
fn distant_changes_keep_real_coordinates_and_omit_the_unchanged_gap() {
    use std::fmt::Write as _;
    let mut source = String::new();
    for line in 1..=1050 {
        writeln!(source, "line {line}").unwrap();
    }
    let edit = args(serde_json::json!({"edits": [
        {"search":"line 30\n", "replace":"inserted\nline 30\n"},
        {"search":"line 1030\n", "replace":""}
    ]}));
    let diff = preview(Some(&source), &edit).unwrap();
    assert_eq!(diff.counts(), (1, 1));
    assert_eq!(diff.number_width(), 4);
    assert!(
        diff.lines
            .iter()
            .any(|line| line.old_number == Some(1030) && line.new_number.is_none())
    );
    assert!(
        diff.lines
            .iter()
            .any(|line| line.old_number == Some(1031) && line.new_number == Some(1031))
    );
    assert!(
        diff.lines
            .iter()
            .any(|line| line.old_number == Some(30) && line.new_number == Some(31))
    );
    assert!(diff.lines.iter().any(|line| line.kind == LineKind::Marker));
}

#[test]
fn the_second_occurrence_is_not_rendered_as_the_first() {
    let edit =
        args(serde_json::json!({"edits":[{"search":"repeat\n", "replace":"", "occurrence":2}]}));
    let source = "start\nrepeat\nrepeat\nend\n";
    let diff = preview(Some(source), &edit).unwrap();
    assert!(
        diff.lines
            .iter()
            .any(|line| line.kind == LineKind::Removed && line.old_number == Some(3))
    );
    assert!(diff.lines.iter().any(|line| line.kind == LineKind::Context
        && line.old_number == Some(2)
        && line.new_number == Some(2)));
}

#[test]
fn crlf_and_missing_final_newline_are_rendered_without_inventing_lines() {
    let edit = args(serde_json::json!({"edits":[{"search":"after", "replace":"after\n"}]}));
    let diff = preview(Some("before\r\nafter"), &edit).unwrap();
    assert_eq!(texts(&diff), vec!["-after", "+after"]);
    assert_eq!(
        diff.lines[0].text, "after",
        "the CR is not part of the text"
    );
    let added = diff
        .lines
        .iter()
        .find(|line| line.kind == LineKind::Added)
        .unwrap();
    assert_eq!(
        added.new_number, None,
        "the shared diff carries no positions for an unlocated fragment"
    );
}

#[test]
fn legacy_and_unresolved_previews_do_not_guess_positions() {
    let edit = args(serde_json::json!({"edits":[{"search":"duplicate", "replace":"new"}]}));
    for source in [None, Some("duplicate\nduplicate\n"), Some("not a match")] {
        let diff = preview(source, &edit).unwrap();
        assert_eq!(diff.number_width(), 0);
        assert_eq!(diff.counts(), (1, 1));
    }
}

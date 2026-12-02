//! Edit diffs: context from the source, both layouts.

use super::{Diff, DiffMode, EditArgs, LineKind};

fn args(json: serde_json::Value) -> EditArgs {
    serde_json::from_value(json).expect("edit args")
}

#[test]
fn an_edits_array_becomes_a_diff() {
    let arguments = args(serde_json::json!({
        "edits": [
            { "search": "one\ntwo", "replace": "ONE" },
            { "search": "three", "replace": "THREE\nfour" }
        ]
    }));
    let diff = Diff::from_call(None, &arguments).expect("diff");
    assert_eq!(diff.lines[0].text, "one");
    assert_eq!(diff.lines[1].text, "two");
    assert_eq!(diff.lines.last().expect("line").text, "four");
}

#[test]
fn a_direct_pair_becomes_a_diff() {
    let arguments = args(serde_json::json!({ "old_string": "before", "new_string": "after" }));
    let diff = Diff::from_call(None, &arguments).expect("diff");
    assert_eq!(diff.lines[0].kind, LineKind::Removed);
    assert_eq!(diff.lines[0].text, "before");
    assert_eq!(diff.lines[1].kind, LineKind::Added);
    assert_eq!(diff.lines[1].text, "after");
}

#[test]
fn source_adds_surrounding_context() {
    let source = "first\nsecond\nold line\nfourth\nfifth";
    let arguments = args(serde_json::json!({
        "edits": [{ "search": "old line", "replace": "new line" }]
    }));
    let diff = Diff::from_call(Some(source), &arguments).expect("diff");
    let text: Vec<&str> = diff.lines.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(
        text,
        vec!["first", "second", "old line", "new line", "fourth", "fifth"]
    );
    assert_eq!(diff.lines[0].kind, LineKind::Context);
    assert_eq!(diff.lines[2].kind, LineKind::Removed);
    assert_eq!(diff.lines[3].kind, LineKind::Added);
    assert_eq!(diff.lines[5].kind, LineKind::Context);
}

#[test]
fn a_very_large_edit_is_truncated() {
    let search = "old\n".repeat(500);
    let replace = "new\n".repeat(500);
    let arguments = args(serde_json::json!({
        "old_string": search,
        "new_string": replace
    }));

    let diff = Diff::from_call(None, &arguments).expect("diff");

    assert_eq!(diff.lines.len(), 400);
    assert_eq!(
        diff.lines.last().expect("marker").text,
        "... diff truncated"
    );
}

#[test]
fn no_edit_payload_means_no_diff() {
    let arguments = args(serde_json::json!({ "path": "x" }));
    assert_eq!(Diff::from_call(None, &arguments), None);
}

#[test]
fn the_layout_changes_the_row_count() {
    let diff = Diff {
        lines: vec![
            super::Line {
                kind: LineKind::Context,
                text: "ctx".into(),
                old_number: None,
                new_number: None,
            },
            super::Line {
                kind: LineKind::Removed,
                text: "a".into(),
                old_number: None,
                new_number: None,
            },
            super::Line {
                kind: LineKind::Removed,
                text: "b".into(),
                old_number: None,
                new_number: None,
            },
            super::Line {
                kind: LineKind::Added,
                text: "c".into(),
                old_number: None,
                new_number: None,
            },
        ],
    };
    assert_eq!(diff.rows(DiffMode::Unified), 4);
    assert_eq!(diff.rows(DiffMode::Split), 3);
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
    let diff = Diff::from_call(Some(&source), &edit).unwrap();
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
    assert!(
        diff.lines
            .iter()
            .any(|line| line.text == "... unchanged lines ...")
    );
}

#[test]
fn the_second_occurrence_is_not_rendered_as_the_first() {
    let edit =
        args(serde_json::json!({"edits":[{"search":"repeat\n", "replace":"", "occurrence":2}]}));
    let diff = Diff::from_call(Some("start\nrepeat\nrepeat\nend\n"), &edit).unwrap();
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
    let diff = Diff::from_call(Some("before\r\nafter"), &edit).unwrap();
    assert_eq!(diff.lines[0].text, "before");
    assert_eq!(diff.lines[1].text, "after ⟨no final newline⟩");
    assert_eq!(diff.lines[2].text, "after");
    assert_eq!(diff.lines[2].new_number, Some(2));
}

#[test]
fn legacy_and_unresolved_previews_do_not_guess_positions() {
    let edit = args(serde_json::json!({"edits":[{"search":"duplicate", "replace":"new"}]}));
    for source in [None, Some("duplicate\nduplicate\n"), Some("not a match")] {
        let diff = Diff::from_call(source, &edit).unwrap();
        assert_eq!(diff.number_width(), 0);
        assert_eq!(diff.counts(), (1, 1));
    }
}

//! Path resolution and the diff a set prints.

use serde_json::json;

use super::{Step, assign, diff, parse_path, resolve};

fn steps(path: &str) -> Vec<Step> {
    parse_path(path).expect("path")
}

#[test]
fn a_numeric_step_indexes_and_a_named_one_keys() {
    let document = json!({"agents": [{"name": "a", "tools": {"disabled": ["shell"]}}]});

    assert_eq!(
        resolve(&document, &steps("agents.0.tools.disabled")).expect("value"),
        &json!(["shell"])
    );
}

#[test]
fn assigning_replaces_the_value_in_place() {
    let mut document = json!({"agents": [{"name": "a", "tools": {"disabled": []}}]});

    assign(
        &mut document,
        &steps("agents.0.tools.disabled"),
        json!(["shell"]),
    )
    .expect("assign");

    assert_eq!(document["agents"][0]["tools"]["disabled"], json!(["shell"]));
}

#[test]
fn an_index_past_the_end_names_the_path() {
    let mut document = json!({"agents": [{"name": "a"}]});
    let error = assign(&mut document, &steps("agents.1.name"), json!("b")).expect_err("error");

    assert!(error.contains("agents.1"), "{error}");
}

#[test]
fn a_key_inside_an_array_is_refused() {
    let mut document = json!({"agents": [{"name": "a"}]});
    let error = assign(&mut document, &steps("agents.name"), json!("b")).expect_err("error");

    assert!(error.contains("names a key inside an array"), "{error}");
}

#[test]
fn a_missing_step_names_where_it_stopped() {
    let document = json!({"agents": []});
    let error = resolve(&document, &steps("agents.0.tools")).expect_err("error");

    assert!(error.contains("agents.0"), "{error}");
}

#[test]
fn an_empty_step_is_refused() {
    assert!(parse_path("agents..tools").is_err());
    assert!(parse_path("").is_err());
}

#[test]
fn the_diff_keeps_only_the_changed_lines() {
    let before = "{\n  \"a\": 1,\n  \"b\": 2\n}";
    let after = "{\n  \"a\": 1,\n  \"b\": 3\n}";
    let lines = diff(before, after);

    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains("\"b\": 2"), "{lines:?}");
    assert!(lines[1].contains("\"b\": 3"), "{lines:?}");
}

#[test]
fn a_missing_key_is_created_so_a_new_entry_needs_no_manual_edit() {
    let mut document = json!({"agents": [{"name": "a"}]});

    assign(
        &mut document,
        &steps("agents.0.mcpServers.docs.command"),
        json!("npx"),
    )
    .expect("assign");

    assert_eq!(
        document["agents"][0]["mcpServers"]["docs"]["command"],
        "npx"
    );
}

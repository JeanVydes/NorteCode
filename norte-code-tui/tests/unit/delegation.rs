//! The delegation row labels.

use serde_json::json;

use super::label;

#[test]
fn spawn_names_the_profile_and_the_first_line_of_the_task() {
    assert_eq!(
        label(
            "spawn_agent",
            &json!({"agent_id": "explorer", "task": "find it\nand report"}),
            None
        )
        .as_deref(),
        Some("explorer · find it")
    );
}

#[test]
fn spawn_falls_back_to_the_default_agent() {
    assert_eq!(
        label("spawn_agent", &json!({"task": "do it"}), Some("coder")).as_deref(),
        Some("coder · do it")
    );
}

#[test]
fn spawn_without_a_profile_or_a_task_is_empty() {
    assert_eq!(label("spawn_agent", &json!({}), None).as_deref(), Some(""));
}

#[test]
fn a_long_task_is_clipped() {
    let task = "x".repeat(200);
    let label = label("spawn_agent", &json!({"agent_id": "a", "task": task}), None).expect("label");
    assert_eq!(label.chars().count(), "a · ".len() + 80);
    assert!(label.ends_with('…'));
}

#[test]
fn message_names_the_child_and_the_text() {
    assert_eq!(
        label(
            "message_agent",
            &json!({"child_session_id": "c1", "content": "keep going\nmore"}),
            None
        )
        .as_deref(),
        Some("c1 · keep going")
    );
}

#[test]
fn message_reads_the_text_parts_of_an_array() {
    assert_eq!(
        label(
            "message_agent",
            &json!({"child_session_id": "c1", "content": [
                {"type": "text", "text": "hello"},
                {"type": "text", "text": "world"}
            ]}),
            None
        )
        .as_deref(),
        Some("c1 · hello world")
    );
}

#[test]
fn message_without_content_names_the_child() {
    assert_eq!(
        label("message_agent", &json!({"child_session_id": "c1"}), None).as_deref(),
        Some("c1")
    );
}

#[test]
fn the_calls_on_a_child_name_only_the_child() {
    for tool in ["wait_agent", "stop_agent", "delete_agent", "inspect_agent"] {
        assert_eq!(
            label(tool, &json!({"child_session_id": "c1"}), None).as_deref(),
            Some("c1"),
            "{tool}"
        );
    }
}

#[test]
fn a_tool_that_is_not_a_delegation_has_no_label() {
    assert_eq!(label("shell", &json!({"script": "ls"}), None), None);
    assert_eq!(label("wait_agent", &json!({}), None), None);
}

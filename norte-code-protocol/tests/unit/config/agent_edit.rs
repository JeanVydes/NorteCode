//! Editing one agent changes only what was asked.

use serde_json::json;

use super::{McpEdit, edit_agent_mcp, set_agent_compaction};
use norte_code_wire::{CompactionSetting, CompactionWhen};

fn temp_file(name: &str, body: &serde_json::Value) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "norte-agent-edit-{name}-{}-{}.json",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    std::fs::write(&path, serde_json::to_string_pretty(&body).expect("json")).expect("seed");
    path
}

fn read(path: &std::path::Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("read")).expect("json")
}

#[test]
fn an_mcp_toggle_changes_one_server_and_keeps_the_rest() {
    let path = temp_file(
        "mcp",
        &json!({"agents": [
            {"name": "one", "mcpServers": {"browser": {"command": "x", "enabled": true}}},
            {"name": "two", "mcpServers": {"browser": {"command": "y", "enabled": true}}}
        ]}),
    );

    edit_agent_mcp(
        &path,
        "two",
        &McpEdit::SetEnabled {
            server: "browser".to_owned(),
            enabled: false,
        },
    )
    .expect("edit");

    let body = read(&path);
    assert_eq!(body["agents"][0]["mcpServers"]["browser"]["enabled"], true);
    assert_eq!(body["agents"][1]["mcpServers"]["browser"]["enabled"], false);
    assert_eq!(body["agents"][1]["mcpServers"]["browser"]["command"], "y");
    let _ = std::fs::remove_file(path);
}

#[test]
fn an_unknown_server_or_agent_is_named_and_nothing_is_written() {
    let path = temp_file(
        "unknown",
        &json!({"agents": [{"name": "one", "mcpServers": {}}]}),
    );
    let before = std::fs::read_to_string(&path).expect("read");

    let server = edit_agent_mcp(
        &path,
        "one",
        &McpEdit::SetEnabled {
            server: "missing".to_owned(),
            enabled: true,
        },
    )
    .expect_err("server");
    assert!(server.to_string().contains("missing"), "{server}");
    let agent = edit_agent_mcp(
        &path,
        "nobody",
        &McpEdit::SetEnabled {
            server: "x".to_owned(),
            enabled: true,
        },
    )
    .expect_err("agent");
    assert!(agent.to_string().contains("nobody"), "{agent}");

    assert_eq!(std::fs::read_to_string(&path).expect("read"), before);
    let _ = std::fs::remove_file(path);
}

#[test]
fn compaction_settings_are_set_one_at_a_time() {
    let path = temp_file(
        "compaction",
        &json!({"agents": [{"name": "one", "compaction": {"enabled": true, "threshold": 0.9, "keep_recent": 6}}]}),
    );

    set_agent_compaction(
        &path,
        "one",
        CompactionSetting::Threshold { threshold: 0.5 },
    )
    .expect("threshold");
    set_agent_compaction(
        &path,
        "one",
        CompactionSetting::Trigger {
            trigger: CompactionWhen::Eager,
        },
    )
    .expect("trigger");

    let body = read(&path);
    let compaction = &body["agents"][0]["compaction"];
    assert_eq!(compaction["threshold"], 0.5);
    assert_eq!(compaction["trigger"], "eager");
    assert_eq!(compaction["enabled"], true, "untouched settings stay");
    assert_eq!(compaction["keep_recent"], 6);
    let _ = std::fs::remove_file(path);
}

#[test]
fn an_out_of_range_compaction_value_is_refused_before_the_file_is_read() {
    let path = temp_file("range", &json!({"agents": [{"name": "one"}]}));
    let before = std::fs::read_to_string(&path).expect("read");

    assert!(
        set_agent_compaction(
            &path,
            "one",
            CompactionSetting::Threshold { threshold: 0.0 }
        )
        .is_err()
    );
    assert!(
        set_agent_compaction(
            &path,
            "one",
            CompactionSetting::Threshold { threshold: 1.5 }
        )
        .is_err()
    );
    assert!(
        set_agent_compaction(
            &path,
            "one",
            CompactionSetting::KeepRecent { keep_recent: 0 }
        )
        .is_err()
    );

    assert_eq!(std::fs::read_to_string(&path).expect("read"), before);
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_single_agent_file_is_edited_at_its_root() {
    let path = temp_file(
        "root",
        &json!({"name": "solo", "compaction": {"enabled": true}}),
    );

    set_agent_compaction(&path, "solo", CompactionSetting::Enabled { enabled: false })
        .expect("edit");

    assert_eq!(read(&path)["compaction"]["enabled"], false);
    assert_eq!(read(&path)["name"], "solo");
    let _ = std::fs::remove_file(path);
}

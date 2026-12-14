//! Client configuration parsing behavior.

use std::path::Path;

use norte_code_config::cli_runtime::{ReconnectConfig, RetentionConfig};

use super::{ClientConfig, ConfigError, UiConfig, parse_runtime};

const MINIMAL_CONFIG: &str = r#"{"service":{"url":"http://127.0.0.1:8787"}}"#;

#[test]
fn preferences_create_a_config_and_survive_reload_without_erasing_other_fields() {
    let dir = std::env::temp_dir().join(format!("norte-preferences-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("cli.json");
    let mut model = crate::ui_model::UiModel::detached();
    model.preferences.show_tool_output = true;
    model.preferences.send_mode = crate::ui_model::SendMode::Queue;
    model.preferences.diff_mode = crate::diff::DiffMode::Split;
    super::save_preferences_at(&path, &model.preferences).expect("save");
    let raw = std::fs::read_to_string(&path).expect("config");
    let saved: ClientConfig = serde_json::from_str(&raw).expect("reload");
    assert!(saved.ui.show_tool_output);
    assert_eq!(saved.ui.send_mode, Some(crate::ui_model::SendMode::Queue));
    assert_eq!(saved.ui.diff_mode, Some(crate::diff::DiffMode::Split));
    let document: serde_json::Value = serde_json::from_str(&raw).expect("document");
    assert!(document.get("service_lifecycle").is_some());
    std::fs::remove_dir_all(dir).expect("cleanup");
}

#[test]
fn debug_defaults_off_and_can_be_enabled_in_json() {
    let plain: UiConfig = serde_json::from_str("{}").expect("empty UI config");
    assert!(!plain.debug);

    let enabled: UiConfig = serde_json::from_str(r#"{"debug":true}"#).expect("debug config");
    assert!(enabled.debug);
}

#[test]
fn tool_preferences_default_compact_and_load_from_ui_json() {
    let defaults: UiConfig = serde_json::from_str("{}").expect("empty UI config");
    assert!(!defaults.show_tool_output);
    assert!(!defaults.tool_verbosity);

    let configured: UiConfig =
        serde_json::from_str(r#"{"show_tool_output":true,"tool_verbosity":true}"#)
            .expect("tool preferences");
    assert!(configured.show_tool_output);
    assert!(configured.tool_verbosity);
}

#[test]
fn chart_preferences_use_readable_values_in_ui_json() {
    let configured: UiConfig = serde_json::from_str(
        r#"{"chart_density":5,"chart_contrast":1.5,"chart_dot_size":"large"}"#,
    )
    .expect("chart preferences");
    assert_eq!(configured.chart_density, 5);
    assert_eq!(configured.chart_contrast, 1.5);
    assert_eq!(
        configured.chart_dot_size,
        terminalui::components::presentation::DotSize::Large
    );
}

#[test]
fn absent_runtime_blocks_keep_the_documented_defaults() {
    let config: ClientConfig = serde_json::from_str(MINIMAL_CONFIG).expect("minimal config");

    assert_eq!(
        config.reconnect.retry_base_ms,
        ReconnectConfig::default().retry_base_ms
    );
    assert_eq!(
        config.reconnect.retry_max_ms,
        ReconnectConfig::default().retry_max_ms
    );
    assert_eq!(
        config.reconnect.give_up_attempts,
        ReconnectConfig::default().give_up_attempts
    );
    assert_eq!(
        config.reconnect.healthy_stream_s,
        ReconnectConfig::default().healthy_stream_s
    );
    assert_eq!(
        config.retention.transcript_max_items,
        RetentionConfig::default().transcript_max_items
    );
    assert_eq!(
        config.retention.transcript_keep_items,
        RetentionConfig::default().transcript_keep_items
    );
    assert_eq!(
        config.retention.console_max_lines,
        RetentionConfig::default().console_max_lines
    );
    assert_eq!(
        config.retention.console_keep_lines,
        RetentionConfig::default().console_keep_lines
    );
}

#[test]
fn runtime_blocks_from_json_are_read_into_the_local_config() {
    let raw = r#"{
        "service": {"url": "http://127.0.0.1:8787"},
        "reconnect": {"retry_base_ms": 900, "retry_max_ms": 9000, "give_up_attempts": 7, "healthy_stream_s": 25},
        "retention": {"transcript_max_items": 120, "transcript_keep_items": 90, "console_max_lines": 60, "console_keep_lines": 45}
    }"#;
    let config: ClientConfig = serde_json::from_str(raw).expect("configured runtime values");

    assert_eq!(config.reconnect.retry_base_ms, 900);
    assert_eq!(config.reconnect.retry_max_ms, 9000);
    assert_eq!(config.reconnect.give_up_attempts, 7);
    assert_eq!(config.reconnect.healthy_stream_s, 25);
    assert_eq!(config.retention.transcript_max_items, 120);
    assert_eq!(config.retention.transcript_keep_items, 90);
    assert_eq!(config.retention.console_max_lines, 60);
    assert_eq!(config.retention.console_keep_lines, 45);
}

#[test]
fn out_of_range_runtime_values_are_rejected() {
    let raw = r#"{"reconnect":{"retry_base_ms":0}}"#;
    let error = parse_runtime(Path::new("cli.json"), raw).expect_err("zero base delay is invalid");
    assert!(matches!(error, ConfigError::InvalidRuntime { .. }));
    assert!(error.to_string().contains("retry_base_ms"));

    let raw = r#"{"retention":{"transcript_keep_items":2000}}"#;
    let error =
        parse_runtime(Path::new("cli.json"), raw).expect_err("a keep larger than max is invalid");
    assert!(matches!(error, ConfigError::InvalidRuntime { .. }));
}

#[test]
fn malformed_runtime_blocks_are_reported_as_json_errors() {
    let raw = r#"{"reconnect":"fast"}"#;
    let error = parse_runtime(Path::new("cli.json"), raw).expect_err("a string is not a block");
    assert!(matches!(error, ConfigError::Json { .. }));
}

//! The exported schema describes what the loader enforces.

use serde_json::Value;

use super::config_schema;

fn json(schema: &schemars::Schema) -> Value {
    serde_json::to_value(schema).expect("schema serializes")
}

#[test]
fn the_service_schema_lists_every_agent_field() {
    let schema = json(&config_schema().service);
    let agent = &schema["$defs"]["Agent"];
    for key in ["tools", "skills", "mcpServers", "approvals", "delegation"] {
        assert!(agent["properties"].get(key).is_some(), "{key}");
    }
    assert!(
        schema["$defs"]["ToolsConfig"]["properties"]
            .get("confinement")
            .is_some()
    );
}

#[test]
fn the_catalogue_schema_lists_the_values_a_file_may_spell() {
    let schema = json(&config_schema().models);
    let supported = &schema["$defs"]["SupportedParam"];
    let names: Vec<&str> = supported["oneOf"]
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part["const"].as_str())
                .collect()
        })
        .unwrap_or_default();
    assert!(names.contains(&"temperature"), "{names:?}");
    assert!(names.contains(&"structured_output"), "{names:?}");
    let modality = &schema["$defs"]["Modality"];
    assert!(modality["oneOf"].is_array(), "{modality}");
}

#[test]
fn a_default_in_the_schema_is_the_one_the_loader_uses() {
    let schema = json(&config_schema().service);
    let agent = &schema["$defs"]["Agent"];
    assert_eq!(agent["properties"]["name"]["default"], "norte-code");
    assert_eq!(
        schema["$defs"]["CompactionConfig"]["properties"]["threshold"]["default"],
        0.9
    );
}

#[test]
fn schema_and_startup_agree_at_numeric_boundaries() {
    let schema = json(&config_schema().service);
    let defs = &schema["$defs"];
    assert!(
        defs["Agent"]["required"]
            .as_array()
            .is_some_and(|keys| keys.iter().any(|v| v == "id"))
    );
    for (name, path, field, low, high) in [
        (
            "DelegationConfig",
            "delegation",
            "max_concurrent",
            1u32,
            64u32,
        ),
        ("DelegationConfig", "delegation", "max_depth", 1, 8),
        (
            "DelegationConfig",
            "delegation",
            "max_held_messages",
            1,
            1000,
        ),
        (
            "DelegationConfig",
            "delegation",
            "child_idle_ttl_s",
            60,
            31_536_000,
        ),
        ("RetryConfig", "retry", "max_attempts", 0, 10),
        ("RetryConfig", "retry", "max_delay_ms", 0, 600_000),
        ("RetryConfig", "retry", "backoff_ms", 0, 600_000),
    ] {
        let spec = &defs[name]["properties"][field];
        assert_eq!(
            spec["maximum"].as_f64(),
            Some(f64::from(high)),
            "{name}.{field}"
        );
        assert_eq!(
            spec["minimum"].as_f64().unwrap_or_default().to_bits(),
            f64::from(low).to_bits(),
            "{name}.{field}"
        );
        for (value, valid) in [(low, true), (high, true), (high.saturating_add(1), false)] {
            let doc = serde_json::json!({"default_agent":"root", "agents":[{"id":"root", (path):{(field):value}}]});
            assert_eq!(
                super::super::ServiceConfig::from_user_document(doc).is_ok(),
                valid,
                "{name}.{field}={value}"
            );
        }
    }
}

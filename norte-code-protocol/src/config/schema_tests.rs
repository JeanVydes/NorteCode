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

use serde_json::json;

use super::validation::{output_schema_is_supported, validate_output_schema};
use super::{ChildLifetime, SpawnArgs, validate_spawn_args};

#[test]
fn validates_nested_constraints_and_rejects_nonmatching_values() {
    let schema = json!({
        "type": "object",
        "required": ["name", "scores"],
        "additionalProperties": false,
        "properties": {
            "name": { "type": "string", "minLength": 2 },
            "scores": { "type": "array", "minItems": 1, "items": { "type": "integer", "minimum": 0 } }
        }
    });
    assert!(validate_output_schema(
        &schema,
        r#"{"name":"Ada","scores":[1,2]}"#
    ));
    assert!(!validate_output_schema(
        &schema,
        r#"{"name":"A","scores":[1]}"#
    ));
    assert!(!validate_output_schema(
        &schema,
        r#"{"name":"Ada","scores":[-1]}"#
    ));
    assert!(!validate_output_schema(
        &schema,
        r#"{"name":"Ada","scores":[1],"extra":true}"#
    ));
}

#[test]
fn rejects_unknown_types_and_unsupported_keywords_instead_of_ignoring_them() {
    assert!(!validate_output_schema(&json!({"type":"made_up"}), "1"));
    assert!(!validate_output_schema(
        &json!({"type":"string", "pattern":"^[a-z]+$"}),
        "abc"
    ));
    assert!(!validate_output_schema(
        &json!({"type":"object", "required":["x"]}),
        "[]"
    ));
}

#[test]
fn supports_type_unions_constants_and_numeric_bounds() {
    assert!(validate_output_schema(
        &json!({"type":["string","null"]}),
        "null"
    ));
    assert!(validate_output_schema(
        &json!({"const":3,"exclusiveMinimum":2}),
        "3"
    ));
    assert!(!validate_output_schema(
        &json!({"const":3,"maximum":2}),
        "3"
    ));
}

#[test]
fn schema_definitions_are_rejected_when_constraints_cannot_be_enforced() {
    assert!(output_schema_is_supported(&json!({
        "type": "object",
        "properties": { "count": { "type": "integer", "minimum": 1 } }
    })));
    assert!(!output_schema_is_supported(&json!({
        "type": "string",
        "pattern": "^[a-z]+$"
    })));
    assert!(!output_schema_is_supported(&json!({
        "type": "string",
        "minLength": "long"
    })));
    assert!(!output_schema_is_supported(&json!({
        "type": "object",
        "properties": { "nested": { "type": "mystery" } }
    })));
    assert!(!validate_output_schema(
        &json!({ "type": "number", "multipleOf": 0 }),
        "4"
    ));
    assert!(!output_schema_is_supported(&json!({
        "type": "array",
        "minItems": 4,
        "maxItems": 2
    })));
    let mut deeply_nested = json!({ "type": "string" });
    for _ in 0..40 {
        deeply_nested = json!({ "type": "array", "items": deeply_nested });
    }
    assert!(!output_schema_is_supported(&deeply_nested));
}

#[test]
fn spawn_agent_rejects_empty_or_oversized_work_descriptions() {
    let args = |task: String, title: Option<String>| SpawnArgs {
        agent_id: None,
        task,
        title,
        detach: false,
        lifetime: ChildLifetime::default(),
        output_schema: None,
        context_mode: None,
        delete_after: false,
    };

    assert!(
        validate_spawn_args(&args(" \n ".to_owned(), None))
            .is_some_and(|error| error.contains("INVALID_TASK"))
    );
    assert!(
        validate_spawn_args(&args("x".repeat(32_769), None))
            .is_some_and(|error| error.contains("TASK_TOO_LONG"))
    );
    assert!(
        validate_spawn_args(&args(
            "Implement the bounded change".to_owned(),
            Some("x".repeat(121))
        ))
        .is_some_and(|error| error.contains("TITLE_TOO_LONG"))
    );
    assert!(
        validate_spawn_args(&SpawnArgs {
            agent_id: Some("x".repeat(129)),
            task: "Implement the bounded change".to_owned(),
            title: None,
            detach: false,
            lifetime: ChildLifetime::default(),
            output_schema: None,
            context_mode: None,
            delete_after: false,
        })
        .is_some_and(|error| error.contains("AGENT_ID_TOO_LONG"))
    );
    assert!(
        validate_spawn_args(&args(
            "Implement the bounded change".to_owned(),
            Some("focused task".to_owned())
        ))
        .is_none()
    );
}

#[test]
fn tool_arguments_reject_unknown_fields_and_enum_values() {
    assert!(
        serde_json::from_value::<super::ListArgs>(json!({
            "state": ["NOT_A_CHILD_STATE"]
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<super::ListArgs>(json!({
            "unexpected": true
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<super::InspectArgs>(json!({
            "child_session_id": "00000000-0000-4000-8000-000000000000",
            "view": "unrecognized"
        }))
        .is_err()
    );
}

#[test]
fn tool_schemas_advertise_runtime_argument_bounds() {
    let spawn = serde_json::to_value(schemars::schema_for!(SpawnArgs)).expect("spawn schema");
    assert_eq!(spawn["properties"]["task"]["minLength"], 1);
    assert_eq!(spawn["properties"]["task"]["maxLength"], 32_768);
    assert_eq!(spawn["properties"]["title"]["maxLength"], 120);

    let stop = serde_json::to_value(schemars::schema_for!(super::StopArgs)).expect("stop schema");
    assert_eq!(stop["properties"]["timeout_s"]["minimum"], 1);
    assert_eq!(stop["properties"]["timeout_s"]["maximum"], 600);
    assert_eq!(stop["properties"]["reason"]["maxLength"], 256);

    let wait = serde_json::to_value(schemars::schema_for!(super::WaitArgs)).expect("wait schema");
    assert_eq!(wait["properties"]["timeout_s"]["maximum"], 600);

    let list = serde_json::to_value(schemars::schema_for!(super::ListArgs)).expect("list schema");
    assert_eq!(list["properties"]["limit"]["minimum"], 1);
    assert_eq!(list["properties"]["limit"]["maximum"], 100);
    assert_eq!(list["properties"]["state"]["minItems"], 1);
    assert_eq!(list["properties"]["state"]["maxItems"], 5);

    let ask =
        serde_json::to_value(schemars::schema_for!(super::AskDelegatorArgs)).expect("ask schema");
    assert_eq!(ask["properties"]["question"]["minLength"], 1);
    assert_eq!(ask["properties"]["question"]["maxLength"], 4_096);
    assert_eq!(ask["properties"]["options"]["minItems"], 1);
    assert_eq!(ask["properties"]["options"]["maxItems"], 8);
    assert_eq!(ask["properties"]["options"]["items"]["maxLength"], 160);
}

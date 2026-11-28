use serde_json::json;

use super::validation::{output_schema_is_supported, validate_output_schema};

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

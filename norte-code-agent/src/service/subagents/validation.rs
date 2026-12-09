//! Checking a child's answer against its requested output schema.

use serde_json::Value;

const SUPPORTED_KEYWORDS: &[&str] = &[
    "type",
    "enum",
    "const",
    "required",
    "properties",
    "additionalProperties",
    "items",
    "minItems",
    "maxItems",
    "minLength",
    "maxLength",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
    "minProperties",
    "maxProperties",
    "description",
    "title",
    "$schema",
    "$id",
];
const MAX_SCHEMA_DEPTH: usize = 32;
const MAX_SCHEMA_NODES: usize = 2_048;
const MAX_SCHEMA_ENTRIES: usize = 1_024;

/// Whether the child output satisfies the supported JSON Schema subset.
pub(crate) fn validate_output_schema(schema: &Value, output: &str) -> bool {
    if !output_schema_is_supported(schema) {
        return false;
    }
    let value =
        serde_json::from_str::<Value>(output).unwrap_or_else(|_| Value::String(output.to_owned()));
    schema_valid(schema, &value)
}

/// Whether the supplied schema can be enforced by this host's validator.
pub(crate) fn output_schema_is_supported(schema: &Value) -> bool {
    output_schema_is_supported_at(schema, 0, &mut 0)
}

fn output_schema_is_supported_at(schema: &Value, depth: usize, nodes: &mut usize) -> bool {
    *nodes = nodes.saturating_add(1);
    if depth > MAX_SCHEMA_DEPTH || *nodes > MAX_SCHEMA_NODES {
        return false;
    }
    let Some(object) = schema.as_object() else {
        return schema.is_boolean();
    };
    !(object
        .keys()
        .any(|key| !SUPPORTED_KEYWORDS.contains(&key.as_str()))
        || !type_constraint_supported(object.get("type"))
        || !enum_constraint_supported(object.get("enum"))
        || !required_constraint_supported(object.get("required"))
        || !nested_schemas_supported(object, depth, nodes)
        || !metadata_supported(object)
        || !count_constraints_supported(object)
        || !number_constraints_supported(object))
}

fn type_constraint_supported(kind: Option<&Value>) -> bool {
    let is_supported = |kind: &Value| {
        kind.as_str().is_some_and(|kind| {
            matches!(
                kind,
                "object" | "array" | "string" | "number" | "integer" | "boolean" | "null"
            )
        })
    };
    match kind {
        None => true,
        Some(Value::String(_)) => kind.is_some_and(is_supported),
        Some(Value::Array(types)) => !types.is_empty() && types.iter().all(is_supported),
        Some(_) => false,
    }
}

fn enum_constraint_supported(value: Option<&Value>) -> bool {
    value.is_none_or(|value| {
        value
            .as_array()
            .is_some_and(|values| !values.is_empty() && values.len() <= MAX_SCHEMA_ENTRIES)
    })
}

fn required_constraint_supported(value: Option<&Value>) -> bool {
    value.is_none_or(|value| {
        value.as_array().is_some_and(|values| {
            values.len() <= MAX_SCHEMA_ENTRIES && values.iter().all(Value::is_string)
        })
    })
}

fn nested_schemas_supported(
    object: &serde_json::Map<String, Value>,
    depth: usize,
    nodes: &mut usize,
) -> bool {
    let properties_valid = object.get("properties").is_none_or(|value| {
        value.as_object().is_some_and(|properties| {
            properties.len() <= MAX_SCHEMA_ENTRIES
                && properties.values().all(|schema| {
                    output_schema_is_supported_at(schema, depth.saturating_add(1), nodes)
                })
        })
    });
    properties_valid
        && object.get("items").is_none_or(|schema| {
            output_schema_is_supported_at(schema, depth.saturating_add(1), nodes)
        })
        && object.get("additionalProperties").is_none_or(|schema| {
            schema.is_boolean()
                || output_schema_is_supported_at(schema, depth.saturating_add(1), nodes)
        })
}

fn metadata_supported(object: &serde_json::Map<String, Value>) -> bool {
    ["title", "description", "$schema", "$id"]
        .iter()
        .all(|key| object.get(*key).is_none_or(Value::is_string))
}

fn count_constraints_supported(object: &serde_json::Map<String, Value>) -> bool {
    [
        ("minItems", "maxItems"),
        ("minLength", "maxLength"),
        ("minProperties", "maxProperties"),
    ]
    .iter()
    .all(|(min_key, max_key)| {
        let min = object.get(*min_key).map(Value::as_u64);
        let max = object.get(*max_key).map(Value::as_u64);
        min.is_none_or(|value| value.is_some())
            && max.is_none_or(|value| value.is_some())
            && min
                .flatten()
                .zip(max.flatten())
                .is_none_or(|(min, max)| min <= max)
    })
}

fn number_constraints_supported(object: &serde_json::Map<String, Value>) -> bool {
    for key in ["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum"] {
        if object
            .get(key)
            .is_some_and(|value| value.as_f64().is_none_or(|number| !number.is_finite()))
        {
            return false;
        }
    }
    let minimum = object.get("minimum").and_then(Value::as_f64);
    let maximum = object.get("maximum").and_then(Value::as_f64);
    let exclusive_minimum = object.get("exclusiveMinimum").and_then(Value::as_f64);
    let exclusive_maximum = object.get("exclusiveMaximum").and_then(Value::as_f64);
    !(minimum.zip(maximum).is_some_and(|(min, max)| min > max)
        || exclusive_minimum
            .zip(exclusive_maximum)
            .is_some_and(|(min, max)| min >= max)
        || object.get("multipleOf").is_some_and(|value| {
            value
                .as_f64()
                .is_none_or(|number| !number.is_finite() || number <= 0.0)
        }))
}

fn schema_valid(schema: &Value, value: &Value) -> bool {
    let Some(object) = schema.as_object() else {
        return schema.as_bool().unwrap_or(false);
    };
    if object
        .keys()
        .any(|key| !SUPPORTED_KEYWORDS.contains(&key.as_str()))
    {
        return false;
    }
    if let Some(kind) = object.get("type") {
        let matches = match kind {
            Value::String(kind) => type_matches(kind, value),
            Value::Array(types) => types
                .iter()
                .any(|kind| kind.as_str().is_some_and(|kind| type_matches(kind, value))),
            _ => false,
        };
        if !matches {
            return false;
        }
    }
    if object
        .get("const")
        .is_some_and(|candidate| candidate != value)
    {
        return false;
    }
    if object.get("enum").is_some_and(|values| {
        !values
            .as_array()
            .is_some_and(|values| values.contains(value))
    }) {
        return false;
    }
    if !validate_object(object, value) || !validate_array(object, value) {
        return false;
    }
    validate_string(object, value) && validate_number(object, value)
}

fn type_matches(kind: &str, value: &Value) -> bool {
    match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => {
            value.as_number().is_some_and(serde_json::Number::is_i64)
                || value.as_number().is_some_and(serde_json::Number::is_u64)
        }
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        _ => false,
    }
}

fn validate_object(schema: &serde_json::Map<String, Value>, value: &Value) -> bool {
    let Some(fields) = value.as_object() else {
        return !schema.contains_key("required")
            && !schema.contains_key("properties")
            && !schema.contains_key("additionalProperties")
            && !schema.contains_key("minProperties")
            && !schema.contains_key("maxProperties");
    };
    if let Some(required) = schema.get("required") {
        let Some(required) = required.as_array() else {
            return false;
        };
        if required
            .iter()
            .any(|name| name.as_str().is_none_or(|name| !fields.contains_key(name)))
        {
            return false;
        }
    }
    if !count_in_range(
        fields.len(),
        schema.get("minProperties"),
        schema.get("maxProperties"),
    ) {
        return false;
    }
    if let Some(properties) = schema.get("properties") {
        let Some(properties) = properties.as_object() else {
            return false;
        };
        for (name, value) in fields {
            if let Some(subschema) = properties.get(name) {
                if !schema_valid(subschema, value) {
                    return false;
                }
            } else if schema.get("additionalProperties") == Some(&Value::Bool(false)) {
                return false;
            } else if let Some(additional) = schema.get("additionalProperties")
                && !additional.is_boolean()
                && !schema_valid(additional, value)
            {
                return false;
            }
        }
    }
    true
}

fn validate_array(schema: &serde_json::Map<String, Value>, value: &Value) -> bool {
    let Some(items) = value.as_array() else {
        return !schema.contains_key("items")
            && !schema.contains_key("minItems")
            && !schema.contains_key("maxItems");
    };
    if !count_in_range(items.len(), schema.get("minItems"), schema.get("maxItems")) {
        return false;
    }
    schema
        .get("items")
        .is_none_or(|item_schema| items.iter().all(|item| schema_valid(item_schema, item)))
}

fn validate_string(schema: &serde_json::Map<String, Value>, value: &Value) -> bool {
    let Some(text) = value.as_str() else {
        return !schema.contains_key("minLength") && !schema.contains_key("maxLength");
    };
    count_in_range(
        text.chars().count(),
        schema.get("minLength"),
        schema.get("maxLength"),
    )
}

fn validate_number(schema: &serde_json::Map<String, Value>, value: &Value) -> bool {
    let Some(number) = value.as_f64() else {
        return ![
            "minimum",
            "maximum",
            "exclusiveMinimum",
            "exclusiveMaximum",
            "multipleOf",
        ]
        .iter()
        .any(|key| schema.contains_key(*key));
    };
    for key in ["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum"] {
        if let Some(limit) = schema.get(key).and_then(Value::as_f64) {
            let valid = match key {
                "minimum" => number >= limit,
                "maximum" => number <= limit,
                "exclusiveMinimum" => number > limit,
                "exclusiveMaximum" => number < limit,
                // Every other keyword was filtered before this match.
                _ => false,
            };
            if !valid {
                return false;
            }
        }
    }
    schema
        .get("multipleOf")
        .and_then(Value::as_f64)
        .is_none_or(|factor| {
            factor > 0.0 && (number / factor - (number / factor).round()).abs() < 1e-9
        })
}

fn count_in_range(count: usize, min: Option<&Value>, max: Option<&Value>) -> bool {
    min.is_none_or(|value| value.as_u64().is_some_and(|min| count as u64 >= min))
        && max.is_none_or(|value| value.as_u64().is_some_and(|max| count as u64 <= max))
}

/// Shortens text to at most `max` characters for a bounded summary.
pub(crate) fn clip_chars(text: &str, max: usize) -> String {
    let clipped: String = text.chars().take(max).collect();
    if text.chars().count() > max {
        format!("{clipped}…")
    } else {
        clipped
    }
}

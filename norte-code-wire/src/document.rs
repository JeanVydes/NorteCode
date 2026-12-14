//! Safe locations for malformed structured input. A dynamic map key can be a credential.

use std::fmt::Write as _;

pub use schemars::JsonSchema;
use serde_json::Value;
use serde_path_to_error::{Path, Segment};

/// Formats only declared property names and sequence indices. Redacts arbitrary map
/// keys, enum payloads and anything whose schema cannot be resolved unambiguously.
/// Builds the schema only for a failed decode.
#[must_use]
pub fn field_path<T: JsonSchema>(path: &Path) -> String {
    fields::<T>(path.iter())
}

/// Formats field segments reported by a shape validator with the same redaction
/// as a type error. Dynamic keys and enum payloads are never returned.
#[must_use]
pub fn fields<'a, T: JsonSchema>(segments: impl IntoIterator<Item = &'a Segment>) -> String {
    let schema = schemars::schema_for!(T);
    let root = schema.as_value();
    let mut node = root;
    let mut location = String::new();
    for segment in segments {
        // Generated references are local. A cycle or absent target fails closed.
        for _ in 0..8 {
            let Some(reference) = node.get("$ref").and_then(Value::as_str) else {
                break;
            };
            node = reference
                .strip_prefix('#')
                .and_then(|ptr| root.pointer(ptr))
                .unwrap_or(&Value::Null);
        }
        match segment {
            Segment::Seq { index } => {
                let _ = write!(location, "[{index}]");
                node = node.get("items").unwrap_or(&Value::Null);
            }
            Segment::Map { key } => {
                if !location.is_empty() {
                    location.push('.');
                }
                if let Some(next) = node.get("properties").and_then(|props| props.get(key)) {
                    location.push_str(key);
                    node = next;
                } else {
                    location.push('*');
                    node = node.get("additionalProperties").unwrap_or(&Value::Null);
                }
            }
            Segment::Enum { .. } | Segment::Unknown => {
                if !location.is_empty() {
                    location.push('.');
                }
                location.push('*');
                node = &Value::Null;
            }
        }
    }
    if location.is_empty() {
        ".".to_owned()
    } else {
        location
    }
}

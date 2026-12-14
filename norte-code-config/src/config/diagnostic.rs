//! Strict static diagnostics for a service document that already passed type validation.
use super::{
    Agent, ConfigError, RaepLimitsConfig, ScopedToolPolicy, ServiceConfig, loading::invalid,
};

use serde_ignored::Path;
use serde_json::Value;
use serde_path_to_error::Segment;

fn locate<T: schemars::JsonSchema>(mut path: &Path<'_>) -> String {
    let mut segments = Vec::new();
    loop {
        path = match path {
            Path::Root => break,
            Path::Map { parent, key } => {
                segments.push(Segment::Map { key: key.clone() });
                parent
            }
            Path::Seq { parent, index } => {
                segments.push(Segment::Seq { index: *index });
                parent
            }
            Path::Some { parent }
            | Path::NewtypeStruct { parent }
            | Path::NewtypeVariant { parent } => parent,
        }
    }
    norte_code_wire::document::fields::<T>(segments.iter().rev())
}

fn check<T: schemars::JsonSchema + serde::de::DeserializeOwned>(
    value: Value,
    prefix: &str,
) -> Result<(), ConfigError> {
    let mut first = None;
    let _: T = serde_ignored::deserialize(value, |path| {
        if first.is_none() {
            first = Some(locate::<T>(&path));
        }
    })
    .map_err(|_| invalid("service", "value does not match the service schema"))?;
    if let Some(key) = first {
        return Err(invalid(
            format!("{prefix}{key}"),
            "unknown field; check the service schema (private map keys are redacted)",
        ));
    }
    Ok(())
}

pub(super) fn check_keys(mut value: Value) -> Result<(), ConfigError> {
    if value.get("agents").is_some() {
        return check::<ServiceConfig>(value, "");
    }
    if let Some(root) = value.as_object_mut() {
        if let Some(composition) = root.remove("plugin_composition") {
            check::<norte_code_wire::plugin_manifest::CompositionPolicy>(
                composition,
                "plugin_composition.",
            )?;
        }
        if let Some(limits) = root.remove("raep_limits") {
            check::<RaepLimitsConfig>(limits, "raep_limits.")?;
        }
        if let Some(policy) = root.remove("tool_policy") {
            check::<ScopedToolPolicy>(policy, "tool_policy.")?;
        }
    }
    check::<Agent>(value, "")
}

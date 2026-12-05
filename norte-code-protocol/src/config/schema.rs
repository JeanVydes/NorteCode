//! The configuration schema, exported from the types that load it.
//!
//! The tables in `CONFIG.md` are rendered from this, so a default or a bound
//! cannot be documented differently from the value the loader enforces: the
//! same derive that describes the struct describes the table.

/// The JSON Schema of `service.json` and `cli.json`.
#[derive(serde::Serialize)]
pub struct Schemas {
    /// `service.json`.
    pub service: schemars::Schema,
    /// `cli.json`.
    pub cli: schemars::Schema,
}

/// The schema of the configuration files.
#[must_use]
pub fn config_schema() -> Schemas {
    Schemas {
        service: schemars::schema_for!(super::ServiceConfig),
        cli: schemars::schema_for!(super::CliConfig),
    }
}

/// The schema as the JSON a tool reads.
///
/// # Errors
///
/// Returns the serialization error, which cannot happen for a schema.
pub fn schema_json() -> serde_json::Result<String> {
    serde_json::to_string_pretty(&config_schema())
}

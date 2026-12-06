//! The configuration schema, exported from the types that load it.
//!
//! The tables in `CONFIG.md` and in the CLI skill are rendered from this, so a
//! default or a bound cannot be documented differently from the value the
//! loader enforces: the same derive that describes the struct describes the
//! table.

use norte_code_wire::catalog::{Models, Providers};

/// The JSON Schema of every configuration and catalogue file.
#[derive(serde::Serialize)]
pub struct Schemas {
    /// `service.json`.
    pub service: schemars::Schema,
    /// `cli.json`.
    pub cli: schemars::Schema,
    /// `providers.json`.
    pub providers: schemars::Schema,
    /// `models.json`.
    pub models: schemars::Schema,
}

/// The schema of the configuration files.
#[must_use]
pub fn config_schema() -> Schemas {
    Schemas {
        service: schemars::schema_for!(super::ServiceConfig),
        cli: schemars::schema_for!(super::CliConfig),
        providers: schemars::schema_for!(Providers),
        models: schemars::schema_for!(Models),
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

#[cfg(test)]
#[path = "../../tests/unit/config/schema.rs"]
mod tests;

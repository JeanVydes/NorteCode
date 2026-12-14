//! Offline startup diagnostics. Never resolve credentials or serialize a profile's private fields.

use std::path::Path;

use norte_code_config::{ServiceConfig, project_config_path, user_config_path};
use norte_code_core::catalog::{Catalog, catalog_dir};

use crate::output;

pub(crate) fn validate_file(file: Option<&Path>, workspace: Option<&Path>) -> Result<(), String> {
    if let Some(path) = file {
        output::print_kv("service", &path.display().to_string());
        let config = ServiceConfig::check_user_file(path).map_err(|error| error.to_string())?;
        summary(&config);
        return Ok(());
    }
    let user = user_config_path().ok_or("could not resolve user service.json")?;
    let current = std::env::current_dir().map_err(|error| error.to_string())?;
    let project = project_config_path(workspace.unwrap_or(&current));
    let directory = catalog_dir().map_err(|error| error.to_string())?;
    let models = directory.join("models.json");
    let providers = directory.join("providers.json");
    for (label, path) in [
        ("user service", &user),
        ("workspace overlay", &project),
        ("providers", &providers),
        ("models", &models),
    ] {
        output::print_kv(label, &path.display().to_string());
    }
    let mut errors = Vec::new();
    match ServiceConfig::check_sources(Some(&user), Some(&project)) {
        Ok(config) => summary(&config),
        Err(error) => errors.push(format!("service: {error}")),
    }
    match Catalog::for_startup(&providers, &models) {
        Ok(catalog) => {
            output::print_kv("catalogue models", &catalog.model_count().to_string());
            output::print_kv(
                "catalogue compatibility",
                "supported_params reads legacy max_tokens and stop as max_output_tokens and stop_sequences; originals are unchanged",
            );
        }
        Err(error) => errors.push(format!("catalogue: {error}")),
    }
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    println!(
        "  {} startup configuration is valid (no service started)",
        output::ok("✓")
    );
    Ok(())
}

fn summary(config: &ServiceConfig) {
    output::print_kv("service format version", &config.version.to_string());
    output::print_kv("default agent", &config.default_agent);
    let cap = config
        .raep_limits
        .max_concurrent_subagents_global
        .map_or_else(|| "none".to_owned(), |value| value.to_string());
    output::print_kv("host-wide child limit", &cap);
    for agent in &config.agents {
        output::print_kv("agent", &agent.id);
        output::print_kv("  delegation targets", &agent.delegates.len().to_string());
        output::print_kv(
            "  children per parent",
            &agent.delegation.max_concurrent.to_string(),
        );
        output::print_kv("  retries", &agent.retry.max_attempts.to_string());
        output::print_kv("  max depth", &agent.delegation.max_depth.to_string());
        output::print_kv("  MCP servers", &agent.mcp_servers.len().to_string());
        output::print_kv(
            "  custom prompt",
            if agent.system_prompt.is_some() {
                "yes (redacted)"
            } else {
                "no"
            },
        );
    }
}

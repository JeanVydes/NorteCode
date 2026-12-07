use crate::output;
use std::fs;

pub(crate) fn config() -> Result<(), String> {
    output::print_heading("config");
    let path = norte_code_protocol::config::user_config_path()
        .ok_or("could not resolve the user config path")?;
    if !path.exists() {
        println!(
            "  {} no service.json at {}",
            output::muted("○"),
            path.display()
        );
        return Ok(());
    }
    let raw = fs::read_to_string(&path).map_err(|e| format!("{e}"))?;
    let config: norte_code_protocol::config::ServiceConfig =
        serde_json::from_str(&raw).map_err(|e| format!("could not parse service.json: {e}"))?;
    output::print_kv("config file", &path.display().to_string());
    output::print_kv("default agent", &config.default_agent);
    output::print_kv("agents", &config.agents.len().to_string());
    output::print_heading("agents");
    for agent in &config.agents {
        println!(
            "  {} {}",
            output::accent(&agent.name),
            output::muted(&agent.description.clone().unwrap_or_default())
        );
        output::print_kv("  delegates", &agent.delegates.join(", "));
        output::print_kv(
            "  model",
            &agent
                .default_model
                .clone()
                .unwrap_or_else(|| "(inherited)".to_owned()),
        );
        output::print_kv(
            "  provider",
            &agent
                .default_provider
                .clone()
                .unwrap_or_else(|| "(inherited)".to_owned()),
        );
        output::print_kv("  reasoning", &format!("{:?}", agent.reasoning.default));
        output::print_kv("  approvals allow", &agent.approvals.allow.join(", "));
        output::print_kv("  approvals deny", &agent.approvals.deny.join(", "));
        output::print_kv("  skills enabled", &agent.skills.enabled.to_string());
        output::print_kv("  mcp servers", &agent.mcp_servers.len().to_string());
        println!();
    }
    // cli.json
    if let Some(path) = norte_code_protocol::config::user_cli_path() {
        if path.exists() {
            output::print_heading("cli");
            output::print_kv("cli file", &path.display().to_string());
            let raw = fs::read_to_string(&path).map_err(|e| format!("{e}"))?;
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) {
                if let Some(url) = value.get("service_url").and_then(|v| v.as_str()) {
                    output::print_kv("service url", url);
                }
                if let Some(agent) = value.get("agent_id").and_then(|v| v.as_str()) {
                    output::print_kv("agent id", agent);
                }
            }
        }
    }
    Ok(())
}

//! Safe, nonsecret profile projections shared by registered discovery and bound session inspection.
use serde_json::Value;

impl From<super::Agent> for norte_code_wire::AgentProfileSummary {
    fn from(config: super::Agent) -> Self {
        let tools = &config.tools;
        let shell = tools.shell_limits;
        let sandbox = &tools.confinement.sandbox;
        let skills = &config.skills;

        norte_code_wire::AgentProfileSummary {
            description: config.description,
            author: config.author,
            origin_url: config.origin_url.as_deref().and_then(public_origin),
            default_subagent_delegation: config.default_subagent_delegation,
            delegates: config.delegates,
            reasoning: reasoning_summary(&config.reasoning.default),
            compaction: norte_code_wire::AgentCompactionSummary {
                enabled: config.compaction.enabled,
                threshold: config.compaction.threshold,
                trigger: config.compaction.trigger,
                keep_recent: config.compaction.keep_recent,
            },
            retry: norte_code_wire::AgentRetrySummary {
                max_attempts: config.retry.max_attempts,
                max_delay_ms: config.retry.max_delay_ms,
                backoff_ms: config.retry.backoff_ms,
            },
            delegation: norte_code_wire::AgentDelegationSummary {
                max_depth: config.delegation.max_depth,
                max_concurrent: config.delegation.max_concurrent,
                max_held_messages: config.delegation.max_held_messages,
            },
            max_iterations: config.max_iterations,
            tools: norte_code_wire::AgentToolSummary {
                auto_turn_on_job_end: tools.auto_turn_on_job_end,
                workspace_only: tools.confinement.workspace_only,
                sandbox_enabled: sandbox.enabled,
                sandbox_network: sandbox.network,
                allow_indefinite_shell: shell.allow_indefinite,
                shell_default_timeout_ms: shell.default_timeout_ms,
                shell_max_timeout_ms: shell.max_timeout_ms,
                enabled: tools.enabled.clone(),
                disabled: tools.disabled.clone(),
            },
            // Legacy discovery fields, not an executable or complete authorization decision.
            approvals: norte_code_wire::AgentApprovalSummary {
                allow: config.approvals.allow,
                deny: config.approvals.deny,
            },
            skills: norte_code_wire::AgentSkillsSummary {
                enabled: skills.enabled,
                interop: skills.interop,
                allow_scripts: skills.allow_scripts,
                max_skills: skills.max_skills,
                extra_path_count: skills.paths.len(),
            },
            plugins: config
                .plugins
                .into_iter()
                .map(|(id, policy)| norte_code_wire::AgentPluginSummary {
                    id: id.to_string(),
                    allow_user_messages: policy.allow_user_messages,
                })
                .collect(),
            mcp_servers: config
                .mcp_servers
                .into_iter()
                .map(|(name, server)| norte_code_wire::AgentMcpSummary {
                    name,
                    enabled: server.enabled,
                    remote: server.is_remote(),
                    allow_count: server.allow.len(),
                    deny_count: server.deny.len(),
                })
                .collect(),
            custom_system_prompt: config.system_prompt.is_some(),
        }
    }
}

/// Discovery names the remote origin, not a credentialed definition URL or private resource path.
fn public_origin(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.origin().ascii_serialization())
}

fn reasoning_summary(value: &Value) -> norte_code_wire::AgentReasoningSummary {
    // Session-local declarations are saved in the wire's canonical tagged form.
    if let Ok(setting) = <norte_code_wire::Reasoning as serde::Deserialize>::deserialize(value) {
        use norte_code_wire::{AgentReasoningSummary as Summary, Reasoning};
        return match setting {
            Reasoning::Automatic => Summary::Automatic,
            Reasoning::Disabled => Summary::Disabled,
            Reasoning::Effort { effort } => Summary::Effort(effort),
            Reasoning::Budget { tokens } => Summary::Budget(tokens),
        };
    }
    match value {
        Value::String(value) if matches!(value.as_str(), "auto" | "automatic") => {
            norte_code_wire::AgentReasoningSummary::Automatic
        }
        Value::String(value) if matches!(value.as_str(), "off" | "disabled") => {
            norte_code_wire::AgentReasoningSummary::Disabled
        }
        Value::String(value) if !value.trim().is_empty() => {
            norte_code_wire::AgentReasoningSummary::Effort(value.clone())
        }
        Value::Object(object) => object
            .get("budget")
            .and_then(Value::as_u64)
            .and_then(|budget| u32::try_from(budget).ok())
            .map_or(
                norte_code_wire::AgentReasoningSummary::Custom,
                norte_code_wire::AgentReasoningSummary::Budget,
            ),
        _ => norte_code_wire::AgentReasoningSummary::Custom,
    }
}

#[cfg(test)]
mod tests {
    use crate::config::Agent;
    use norte_code_wire::AgentProfileSummary;

    #[test]
    fn public_origin_projects_only_the_normalized_http_authority() {
        for (configured, expected) in [
            (
                Some(
                    "https://demo:fixture@docs.example.test:8443/private/profile?version=local#draft",
                ),
                Some("https://docs.example.test:8443"),
            ),
            (
                Some("http://DOCS.example.test:80/a"),
                Some("http://docs.example.test"),
            ),
            (Some("file:///temporary/profile"), None),
            (Some("relative/profile"), None),
            (None, None),
        ] {
            let config = Agent {
                origin_url: configured.map(str::to_owned),
                ..Agent::default()
            };
            let summary = AgentProfileSummary::from(config.clone());
            assert_eq!(summary.origin_url.as_deref(), expected);
            assert_eq!(config.origin_url.as_deref(), configured);
        }
    }
}

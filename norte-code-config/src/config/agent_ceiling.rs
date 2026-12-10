//! Authorization for session-supplied declarations. A declaration never installs host resources.
use super::{Agent, ConfigError, loading::invalid};

fn subset<T: PartialEq>(a: &[T], b: &[T]) -> bool {
    a.iter().all(|v| b.contains(v))
}
fn limit(a: Option<usize>, b: Option<usize>) -> bool {
    b.is_none_or(|n| a.is_some_and(|v| v <= n))
}

fn tool_checks(host: &super::ToolsConfig, t: &super::ToolsConfig) -> [(&'static str, bool); 7] {
    [
        (
            "tools",
            (host.enabled.is_empty()
                || (!t.enabled.is_empty()
                    && t.enabled
                        .iter()
                        .all(|id| host.enabled.contains(id) || t.disabled.contains(id))))
                && subset(&host.disabled, &t.disabled),
        ),
        (
            "tools.confinement",
            (!host.confinement.workspace_only || t.confinement.workspace_only)
                && (!host.confinement.sandbox.enabled || t.confinement.sandbox.enabled)
                && (!t.confinement.sandbox.network || host.confinement.sandbox.network)
                && subset(
                    &t.confinement.sandbox.writable,
                    &host.confinement.sandbox.writable,
                ),
        ),
        (
            "tools.shell_limits",
            (!t.shell_limits.allow_indefinite || host.shell_limits.allow_indefinite)
                && t.shell_limits.max_timeout_ms <= host.shell_limits.max_timeout_ms
                && t.shell_limits.default_timeout_ms <= host.shell_limits.max_timeout_ms,
        ),
        (
            "tools.read_limits",
            t.read_limits.max_file_bytes <= host.read_limits.max_file_bytes
                && t.read_limits.max_output_bytes <= host.read_limits.max_output_bytes
                && t.read_limits.max_lines <= host.read_limits.max_lines
                && t.read_limits.max_line_width <= host.read_limits.max_line_width
                && t.read_limits.max_matches <= host.read_limits.max_matches,
        ),
        (
            "tools.plugin_messages",
            (!t.plugin_messages.enabled || host.plugin_messages.enabled)
                && (!t.plugin_messages.allow_media || host.plugin_messages.allow_media)
                && t.plugin_messages.max_messages_per_turn
                    <= host.plugin_messages.max_messages_per_turn
                && t.plugin_messages.max_bytes <= host.plugin_messages.max_bytes,
        ),
        (
            "tools.output_limits",
            t.command_max_model_bytes <= host.command_max_model_bytes
                && t.verbose_tool_output_chars <= host.verbose_tool_output_chars,
        ),
        (
            "tools.auto_turn_on_job_end",
            !t.auto_turn_on_job_end || host.auto_turn_on_job_end,
        ),
    ]
}

pub(super) fn check(h: &Agent, a: &Agent) -> Result<(), ConfigError> {
    let checks = [
        ("max_iterations", limit(a.max_iterations, h.max_iterations)),
        (
            "delegates",
            subset(&a.delegates, &h.delegates)
                && a.default_subagent_delegation
                    .as_ref()
                    .is_none_or(|d| a.delegates.contains(d)),
        ),
        (
            "delegation",
            a.delegation.max_depth <= h.delegation.max_depth
                && a.delegation.max_concurrent <= h.delegation.max_concurrent
                && a.delegation.max_held_messages <= h.delegation.max_held_messages
                && a.delegation.child_idle_ttl_s <= h.delegation.child_idle_ttl_s,
        ),
        (
            "approvals",
            subset(&a.approvals.allow, &h.approvals.allow)
                && subset(&h.approvals.deny, &a.approvals.deny)
                && subset(&h.approvals.ask, &a.approvals.ask)
                && h.approvals.allow.iter().all(|name| {
                    a.approvals.allow.contains(name)
                        || a.approvals.deny.contains(name)
                        || a.approvals.ask.contains(name)
                }),
        ),
        (
            "skills",
            (!a.skills.enabled || h.skills.enabled)
                && (!a.skills.allow_scripts || h.skills.allow_scripts)
                && (!a.skills.interop || h.skills.interop)
                && subset(&a.skills.paths, &h.skills.paths)
                && a.skills.max_skills <= h.skills.max_skills
                && a.skills.limits == h.skills.limits,
        ),
        (
            "plugins",
            a.plugins.iter().all(|(id, p)| {
                h.plugins
                    .get(id)
                    .is_some_and(|hp| !p.allow_user_messages || hp.allow_user_messages)
            }),
        ),
        (
            "mcp_limits",
            a.mcp_limits.request_timeout_ms <= h.mcp_limits.request_timeout_ms,
        ),
        (
            "retry",
            a.retry.max_attempts <= h.retry.max_attempts
                && a.retry.max_delay_ms <= h.retry.max_delay_ms,
        ),
        (
            "provider_http",
            a.provider_http.connect_max_retries <= h.provider_http.connect_max_retries
                && a.provider_http.connect_timeout_ms <= h.provider_http.connect_timeout_ms
                && a.provider_http.request_timeout_ms <= h.provider_http.request_timeout_ms
                && a.provider_http.stream_idle_timeout_ms <= h.provider_http.stream_idle_timeout_ms,
        ),
        (
            "mcpServers",
            a.mcp_servers.iter().all(|(name, s)| {
                h.mcp_servers.get(name).is_some_and(|hs| {
                    (!s.enabled || hs.enabled)
                        && (hs.allow.is_empty()
                            || (!s.allow.is_empty()
                                && s.allow
                                    .iter()
                                    .all(|id| hs.allow.contains(id) || s.deny.contains(id))))
                        && subset(&hs.deny, &s.deny)
                })
            }),
        ),
    ];
    for (field, ok) in tool_checks(&h.tools, &a.tools).into_iter().chain(checks) {
        if !ok {
            return Err(invalid(
                field,
                "session definition exceeds or conflicts with the active host policy",
            ));
        }
    }
    Ok(())
}

/// A later host revocation narrows an already admitted request. Keep a nonempty
/// allowlist even when the intersection is empty: an empty config list means "all".
pub(super) fn refresh(host: &Agent, agent: &mut Agent) {
    fn union<T: Clone + PartialEq>(set: &mut Vec<T>, items: &[T]) {
        for item in items {
            if !set.contains(item) {
                set.push(item.clone());
            }
        }
    }
    fn restrict(
        allow: &mut Vec<String>,
        deny: &mut Vec<String>,
        permitted: &[String],
        denied: &[String],
    ) {
        if allow.is_empty() {
            allow.extend_from_slice(permitted);
        } else if !permitted.is_empty() {
            for name in allow.iter().filter(|n| !permitted.contains(n)) {
                if !deny.contains(name) {
                    deny.push(name.clone());
                }
            }
        }
        union(deny, denied);
    }
    restrict(
        &mut agent.tools.enabled,
        &mut agent.tools.disabled,
        &host.tools.enabled,
        &host.tools.disabled,
    );
    agent
        .approvals
        .allow
        .retain(|t| host.approvals.allow.contains(t));
    union(&mut agent.approvals.deny, &host.approvals.deny);
    union(&mut agent.approvals.ask, &host.approvals.ask);
    agent.mcp_servers.retain(|name, s| {
        let Some(base) = host.mcp_servers.get(name) else {
            return false;
        };
        s.enabled &= base.enabled;
        restrict(&mut s.allow, &mut s.deny, &base.allow, &base.deny);
        true
    });
    agent.plugins.retain(|name, p| {
        let Some(base) = host.plugins.get(name) else {
            return false;
        };
        p.allow_user_messages &= base.allow_user_messages;
        true
    });
    agent.delegation.max_concurrent = agent
        .delegation
        .max_concurrent
        .min(host.delegation.max_concurrent);
    agent.delegates.retain(|id| host.delegates.contains(id));
    if agent
        .default_subagent_delegation
        .as_ref()
        .is_some_and(|id| !agent.delegates.contains(id))
    {
        agent.default_subagent_delegation = None;
    }
    if let Some(ceiling) = host.max_iterations {
        agent.max_iterations = Some(agent.max_iterations.map_or(ceiling, |v| v.min(ceiling)));
    }
    agent.tools.confinement.workspace_only |= host.tools.confinement.workspace_only;
    agent.tools.confinement.sandbox.enabled |= host.tools.confinement.sandbox.enabled;
    agent.tools.confinement.sandbox.network &= host.tools.confinement.sandbox.network;
    agent
        .tools
        .confinement
        .sandbox
        .writable
        .retain(|p| host.tools.confinement.sandbox.writable.contains(p));
    agent.skills.enabled &= host.skills.enabled;
    agent.skills.allow_scripts &= host.skills.allow_scripts;
    agent.skills.interop &= host.skills.interop;
    agent.skills.paths.retain(|p| host.skills.paths.contains(p));
    agent.skills.max_skills = agent.skills.max_skills.min(host.skills.max_skills);
}

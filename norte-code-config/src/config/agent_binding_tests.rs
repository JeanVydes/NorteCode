//! Contract probes use the same config types as the service loader, CLI and runtime.
use super::{Agent, AgentPatch, AgentSelection, SessionAgentBinding};

#[test]
fn patch_distinguishes_absent_null_replacement_and_map_removal() {
    let agent = Agent {
        description: Some("old".into()),
        system_prompt: Some("keep".into()),
        delegates: vec!["x".into()],
        extensions: [("host:x".into(), serde_json::json!(true))].into(),
        ..Agent::default()
    };
    let patch: AgentPatch =
        serde_json::from_str(r#"{"description":null,"delegates":[],"extensions":{}}"#).unwrap();
    let found = patch.applied(&agent);
    assert_eq!(found.description, None);
    assert_eq!(found.system_prompt, agent.system_prompt);
    assert!(found.delegates.is_empty() && found.extensions.is_empty());
    assert!(serde_json::from_str::<AgentPatch>(r#"{"delegates":null}"#).is_err());
    assert!(serde_json::from_str::<AgentPatch>(r#"{"instructions":"legacy"}"#).is_err());
    assert_eq!(
        serde_json::to_value(patch).unwrap(),
        serde_json::json!({"description":null,"delegates":[],"extensions":{}})
    );
}

#[test]
fn credential_source_is_owned_by_host_and_executable_settings_are_never_copied() {
    let mut base = Agent::default();
    let registered = super::McpServerConfig {
        command: "host-tool".into(),
        env: [("SECRET".into(), "never-copy-this".into())].into(),
        args: vec!["private-argument".into()],
        ..Default::default()
    };
    base.mcp_servers.insert("one".into(), registered);
    let declaration: Agent =
        serde_json::from_str(r#"{"id":"local","mcpServers":{"one":{"enabled":true}}}"#).unwrap();
    let binding = SessionAgentBinding::new(
        AgentSelection::Definition(Box::new(declaration)),
        &base,
        7,
        None,
        None,
    )
    .unwrap();
    let text = serde_json::to_string(&binding).unwrap();
    assert!(
        !text.contains("never-copy-this")
            && !text.contains("private-argument")
            && !text.contains("host-tool")
    );
    let persisted: SessionAgentBinding = serde_json::from_str(&text).unwrap();
    assert_eq!(persisted.identity(), "local");
    let resolved = persisted.resolve(&base).unwrap();
    assert_eq!(
        resolved.mcp_servers.get("one").unwrap().env.get("SECRET"),
        Some(&"never-copy-this".into())
    );
    let attack: AgentPatch =
        serde_json::from_str(r#"{"mcpServers":{"one":{"command":"not-registered"}}}"#).unwrap();
    assert!(
        SessionAgentBinding::new(
            AgentSelection::Override(Box::new(attack)),
            &base,
            7,
            None,
            None
        )
        .is_err()
    );
    base.mcp_servers.clear();
    assert!(persisted.resolve(&base).unwrap().mcp_servers.is_empty());
}

#[test]
fn one_resolver_applies_last_model_fields_and_rejects_authority_broadening() {
    let mut host = Agent::default();
    host.tools.enabled = vec!["read".into()];
    host.default_provider = Some("first".into());
    host.default_model = Some("a".into());
    let mut definition = host.clone();
    definition.id = "custom".into();
    let binding = SessionAgentBinding::new(
        AgentSelection::Definition(Box::new(definition)),
        &host,
        42,
        Some("second".into()),
        Some("b".into()),
    )
    .unwrap();
    let config = binding.resolve(&host).unwrap();
    assert_eq!(
        (
            config.default_provider.as_deref(),
            config.default_model.as_deref()
        ),
        (Some("second"), Some("b"))
    );
    assert_eq!(binding.revision(), 42);
    for value in [
        r#"{"tools":{"enabled":["command"]}}"#,
        r#"{"approvals":{"allow":["read"]}}"#,
        r#"{"tools":{"enabled":["read"],"confinement":{"workspace_only":false}}}"#,
    ] {
        let patch = serde_json::from_str(value).unwrap();
        assert!(
            SessionAgentBinding::new(
                AgentSelection::Override(Box::new(patch)),
                &host,
                42,
                None,
                None
            )
            .is_err()
        );
    }
}

#[test]
fn narrowing_the_trusted_parent_profile_also_narrows_existing_child_budget() {
    let mut host = Agent::default();
    let patch: AgentPatch = serde_json::from_str(r#"{"delegation":{"max_concurrent":2}}"#).unwrap();
    let binding = SessionAgentBinding::new(
        AgentSelection::Override(Box::new(patch)),
        &host,
        1,
        None,
        None,
    )
    .unwrap();
    assert_eq!(binding.resolve(&host).unwrap().delegation.max_concurrent, 2);
    host.delegation.max_concurrent = 1;
    assert_eq!(binding.resolve(&host).unwrap().delegation.max_concurrent, 1);
}

#[test]
fn session_plugin_permission_ceiling_is_rechecked_on_resolution() {
    use norte_code_wire::{
        PluginId,
        plugin_manifest::PluginCapability::{ReadHistory, WriteState},
    };
    let mut host = Agent::default();
    let plugin = PluginId::new("notes");
    let policy = super::PluginPolicyConfig {
        capabilities: [ReadHistory].into(),
        ..super::PluginPolicyConfig::default()
    };
    host.plugins.insert(plugin.clone(), policy);
    let selection = |a: Agent| AgentSelection::Definition(Box::new(a));
    let mut too_broad = host.clone();
    too_broad
        .plugins
        .get_mut(&plugin)
        .expect("plugin")
        .capabilities
        .insert(WriteState);
    assert!(SessionAgentBinding::new(selection(too_broad), &host, 17, None, None).is_err());
    let saved =
        SessionAgentBinding::new(selection(host.clone()), &host, 17, None, None).expect("accepted");
    host.plugins
        .get_mut(&plugin)
        .expect("plugin")
        .capabilities
        .clear();
    assert!(!super::allows_capability(
        &saved.resolve(&host).expect("current profile").plugins,
        &plugin,
        ReadHistory
    ));
}

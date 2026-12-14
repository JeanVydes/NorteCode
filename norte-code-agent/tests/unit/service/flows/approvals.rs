use super::super::*;
mod observed;

#[tokio::test]

async fn a_global_allow_skips_the_approval_prompt() {
    let target = std::env::current_dir()
        .expect("working directory")
        .join("target")
        .join(format!(
            "norte-code-global-allow-{}.txt",
            std::process::id()
        ));
    let _ = std::fs::remove_file(&target);
    let mut config = config();
    config.approvals.allow = vec!["write".to_owned()];
    let service = Arc::new(
        Service::new(
            config,
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory {
                model: write_model(CallId::new(), &target),
            }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "write it".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    assert!(events.iter().any(|event| matches!(
        event.kind,
        ServerEventKind::ToolFinished (ToolFinishedEvent {
            ref tool,
            is_error: false,
            ..
        }) if tool == "write"
    )));
    assert_eq!(
        std::fs::read_to_string(&target).expect("written file"),
        "rules"
    );
    let _ = std::fs::remove_file(&target);
}
#[tokio::test]

async fn a_global_deny_refuses_without_asking() {
    let target = std::env::current_dir()
        .expect("working directory")
        .join("target")
        .join(format!("norte-code-global-deny-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&target);
    let mut config = config();
    config.approvals.deny = vec!["write".to_owned()];
    let service = Arc::new(
        Service::new(
            config,
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory {
                model: write_model(CallId::new(), &target),
            }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "write it".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    assert!(events.iter().any(|event| matches!(
        event.kind,
        ServerEventKind::ToolFinished (ToolFinishedEvent {
            ref tool,
            is_error: true,
            ref error,
            ..
        }) if tool == "write"
            && error.as_deref().is_some_and(|error| error.contains("denied"))
    )));
    assert!(!target.exists());
}
#[tokio::test]

async fn a_global_rule_is_persisted_and_applied() {
    let path = std::env::temp_dir().join(format!(
        "norte-code-approval-rules-{}-{}.json",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let _ = std::fs::remove_file(&path);
    let service = service();
    service.set_config_path(Some(path.clone()));
    let session = SessionId::new();

    service
        .set_approval_rule(None, "write", false, true)
        .await
        .expect("deny rule");
    assert!(service.approval_rules.denies(session, "write"));
    let loaded = Config::load(Some(&path), None).expect("config");
    assert_eq!(loaded.config.approvals.deny, ["write"]);

    service
        .set_approval_rule(None, "write", true, true)
        .await
        .expect("allow rule");
    assert!(!service.approval_rules.denies(session, "write"));
    assert!(!service.approval_rules.denies(session, "write"));
    let loaded = Config::load(Some(&path), None).expect("config");
    assert_eq!(loaded.config.approvals.allow, ["write"]);
    assert!(
        loaded.config.approvals.deny.is_empty(),
        "an allow rule is not a deny"
    );
    let _ = std::fs::remove_file(&path);
}
#[tokio::test]

async fn forgetting_a_global_rule_clears_memory_and_the_config() {
    // "Ask again" is what the third press of the tools panel does, and it has to
    // reach the config file for the same reason a global rule does: a rule
    // forgotten in memory and kept on disk comes back at the next start.
    let path = std::env::temp_dir().join(format!(
        "norte-code-forget-rule-{}-{}.json",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let _ = std::fs::remove_file(&path);
    let service = service();
    service.set_config_path(Some(path.clone()));
    let session = SessionId::new();

    service
        .set_approval_rule(None, "write", false, true)
        .await
        .expect("deny rule");
    assert!(service.approval_rules.denies(session, "write"));

    service
        .forget_approval_rule(None, "write", true)
        .await
        .expect("forget");
    assert!(
        !service.approval_rules.denies(session, "write"),
        "the memory rule is gone"
    );
    let loaded = Config::load(Some(&path), None).expect("config");
    assert!(
        loaded.config.approvals.deny.is_empty(),
        "and the file does not carry it back"
    );
    let _ = std::fs::remove_file(&path);
}
#[tokio::test]

async fn a_tool_list_counts_the_rules_that_decide_each_tool() {
    // The list is what the footer counts and what `/tools` prints, and both
    // read it from here: deny beats allow beats the mode, which is the order
    // the policy itself applies. A list that got the order wrong would show a
    // tool as allowed while the engine refuses it.
    let mut config = config();
    config.approvals.allow = vec!["read".to_owned()];
    config.approvals.deny = vec!["write".to_owned()];
    let service = service_with(config);
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created[0].session.clone().expect("session");
    service
        .set_approval_rule(Some(&key), "shell", true, false)
        .await
        .expect("session rule");

    let statuses = service.tool_rules(Some(&key));
    let find = |name: &str| {
        statuses
            .iter()
            .find(|status| status.name == name)
            .unwrap_or_else(|| panic!("`{name}` is registered: {statuses:?}"))
    };
    assert!(find("read").allowed);
    assert_eq!(find("read").scope, RuleScope::Global, "from the config");
    assert!(!find("write").allowed);
    assert_eq!(find("write").scope, RuleScope::Global);
    assert!(find("shell").allowed);
    assert_eq!(
        find("shell").scope,
        RuleScope::Session,
        "a rule of this session only"
    );
    // A tool nobody wrote a rule for runs, which is what the default scope says
    // and what the panel prints.
    assert!(find("edit").allowed);
    assert_eq!(find("edit").scope, RuleScope::Default);
}
#[tokio::test]

async fn the_shell_is_a_tool_and_no_rule_names_it() {
    // With no rule, a call runs: the gate refuses what somebody wrote down, and
    // nothing else. What the shell may do is the workspace confine's business,
    // and this is the list a person reads before writing the rule.
    let statuses = service().tool_rules(None);
    let shell = statuses
        .iter()
        .find(|status| status.name == "shell")
        .expect("the shell is registered");
    assert!(shell.allowed);
    assert_eq!(shell.scope, RuleScope::Default);
}
#[tokio::test]

async fn an_allowlist_filters_the_registry_and_deny_wins() {
    let mut config = config();
    config.tools.enabled = vec!["read".to_owned(), "grep".to_owned()];
    let service = service_with(config);
    service.set_plugin_tools(vec![plugin_echo()]);
    let read_only = service.start_session(None).await.expect("session");
    let names = |key| {
        service
            .tools(Some(key))
            .expect("registry")
            .specs()
            .iter()
            .map(|spec| spec.name.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(&read_only),
        ["grep", "read"],
        "the allowlist is the whole policy: a tool it names is registered, in registry order"
    );
    let mut config = service.config();
    config.tools.disabled.push("read".to_owned());
    service.replace_test_profile(config);
    let denied = service.start_session(None).await.expect("session");
    assert_eq!(
        names(&denied),
        ["grep"],
        "deny removes exactly what it names and enables nothing else"
    );
    assert_eq!(
        names(&read_only),
        ["grep"],
        "the latest deny reaches existing sessions without altering prior messages"
    );
}
#[tokio::test]

async fn delegated_tool_allowlists_intersect_without_falling_back_to_all() {
    let mut config = config();
    config.tools.enabled = vec!["read".to_owned(), "spawn_agent".to_owned()];
    config.delegates = vec!["explorer".to_owned(), "coder".to_owned()];
    let mut explorer = config.clone();
    explorer.id = "explorer".to_owned();
    explorer.tools.enabled = vec!["read".to_owned()];
    let mut coder = config.clone();
    coder.id = "coder".to_owned();
    coder.tools.enabled = vec!["write".to_owned()];
    let service =
        service_with(config.clone()).with_agent_profiles(std::collections::BTreeMap::from([
            (config.id.clone(), config),
            (explorer.id.clone(), explorer),
            (coder.id.clone(), coder),
        ]));
    let parent = service.start_session(None).await.expect("session");
    let explorer = service
        .subagent_settings(&parent, Some("explorer"))
        .expect("explorer");
    assert!(explorer.tool_selection.allows("read"));
    assert!(!explorer.tool_selection.allows("spawn_agent"));
    let coder = service
        .subagent_settings(&parent, Some("coder"))
        .expect("coder");
    let stats = super::session_stats::StoredStats {
        tool_selection: coder.tool_selection,
        ..Default::default()
    };
    let bytes = serde_json::to_vec(&stats).expect("save");
    let restored: super::session_stats::StoredStats =
        serde_json::from_slice(&bytes).expect("restore");
    assert!(!restored.tool_selection.allows("read"));
    assert!(!restored.tool_selection.allows("write"));
    let legacy: super::session_stats::StoredStats =
        serde_json::from_str(r#"{"disabled_tools":["write"]}"#).expect("read old stats");
    assert!(legacy.tool_selection.allows("read"));
    assert!(!legacy.tool_selection.allows("write"));
}
#[tokio::test]

async fn delegating_to_an_agent_the_profile_does_not_allow_names_the_allowed_list() {
    // The model may not guess the allow-list: when `spawn_agent` names an
    // agent the parent profile does not delegate to, the error tells it
    // exactly which agents are allowed.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let model = Arc::new(
        ScriptedModel::new(reference)
            // Turn 1 (parent): try to delegate to an agent the profile
            // does not allow.
            .turn(vec![
                norte::StreamEvent::ToolCallStart {
                    index: 0,
                    call_id: call,
                    name: "spawn_agent".to_owned(),
                },
                norte::StreamEvent::ToolCallDelta {
                    index: 0,
                    call_id: call,
                    name: None,
                    arguments: serde_json::json!({
                        "task": "What is 2 + 2?",
                        "agent_id": "analyst"
                    })
                    .to_string(),
                },
                norte::StreamEvent::Finish(norte::FinishReason::ToolCalls),
            ])
            // Turn 2 (parent): read the refusal and finish.
            .turn_text("the delegation was refused"),
    );
    let service = Arc::new(
        Service::new(
            subagent_config(),
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory {
                model: Arc::clone(&model) as Arc<dyn Model>,
            }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    service.install_subagent_runner();

    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "delegate".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    assert!(
        events.iter().any(|event| matches!(
            event.kind,
            ServerEventKind::ToolFinished (ToolFinishedEvent {
                ref tool,
                is_error: true,
                ref error,
                ..
            }) if tool == "spawn_agent"
                && error.as_deref().is_some_and(|error| {
                    error.contains("DELEGATE_NOT_ALLOWED") && error.contains("analyst")
                        && error.contains(subagent_config().name.as_str())
                })
        )),
        "the error names the allowed agents: {events:?}"
    );
}

#[tokio::test]
async fn named_profile_approval_edits_stay_with_that_profile_on_disk_and_in_live_sessions() {
    let path = std::env::temp_dir().join(format!("norte-profile-{}.json", uuid::Uuid::new_v4()));
    let primary = config();
    let mut second = primary.clone();
    second.id = "review".to_owned();
    second.system_prompt = Some("review instructions".to_owned());
    let profiles = std::collections::BTreeMap::from([
        (primary.id.clone(), primary.clone()),
        (second.id.clone(), second.clone()),
    ]);
    std::fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "default_agent": primary.id, "agents": [primary, second]
        }))
        .expect("config json"),
    )
    .expect("write config");
    let service = service_with(primary.clone()).with_agent_profiles(profiles);
    service.set_config_path(Some(path.clone()));
    let main = service.start_session(None).await.expect("primary");
    let review = service
        .start_session_for(second.id.clone(), None)
        .await
        .expect("review");
    assert!(
        service
            .require_record(&review)
            .expect("session")
            .1
            .is_none()
    );
    let review_id = service.require_record(&review).expect("review record").0;
    let stored = service.store.load(review_id).await.expect("stored review");
    let history = service
        .store
        .history(stored.head)
        .await
        .expect("review prefix");
    assert_eq!(
        history.iter().map(norte::Message::text).collect::<Vec<_>>(),
        ["review instructions"]
    );
    service
        .set_approval_rule(Some(&review), "write", false, true)
        .await
        .expect("deny review");
    let write_allowed = |session| {
        service
            .tool_rules(Some(session))
            .into_iter()
            .find(|tool| tool.name == "write")
            .expect("write registered")
            .allowed
    };
    assert!(write_allowed(&main));
    assert!(!write_allowed(&review));
    let persisted = norte_code_config::ServiceConfig::load(Some(&path), None).expect("load");
    std::fs::remove_file(&path).expect("remove temporary config");
    assert_eq!(
        persisted.default_agent().expect("default").approvals.deny,
        Vec::<String>::new()
    );
    assert!(
        persisted
            .agents
            .iter()
            .any(|agent| agent.id == second.id && agent.approvals.deny == ["write"])
    );
}

#[tokio::test]
async fn removing_a_profile_does_not_let_its_session_use_default_tools_or_credentials() {
    let main = config();
    let mut retired = main.clone();
    retired.id = "retired".to_owned();
    let live = service_with(main.clone()).with_agent_profiles(std::collections::BTreeMap::from([
        (main.id.clone(), main.clone()),
        (retired.id.clone(), retired.clone()),
    ]));
    let session = live
        .start_session_for(retired.id.clone(), None)
        .await
        .expect("session");
    let live =
        live.with_agent_profiles(std::collections::BTreeMap::from([(main.id.clone(), main)]));
    assert!(
        matches!(live.tools(Some(&session)), Err(ServiceError::UnknownProfile(id)) if id == retired.id)
    );
    assert!(
        matches!(live.missing_model_error_for_session(&session), ServiceError::UnknownProfile(id) if id == retired.id)
    );
}

fn interactive_echo() -> Arc<Service> {
    let mut config = config();
    config.approvals.ask.push("plugin_echo".to_owned());
    let model = Arc::new(
        ScriptedModel::new(scripted_model().reference().clone())
            .turn_tool_call(CallId::new(), "plugin_echo", &serde_json::json!({}))
            .turn_text("done"),
    );
    let service = Arc::new(
        Service::new(
            config,
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory { model }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    service.set_plugin_tools(vec![plugin_echo()]);
    service
}

fn echo_finished(events: &[ServerEvent], is_error: bool) -> bool {
    events.iter().any(|e| matches!(&e.kind,ServerEventKind::ToolFinished(call) if call.tool=="plugin_echo" && call.is_error==is_error))
}

#[tokio::test]
async fn invocation_approval_runs_one_inert_registered_echo() {
    let service = interactive_echo();
    let session = service.start_session(None).await.expect("session");
    let mut updates = service.watch_approvals(&session).expect("local controller");
    let (events, ()) = tokio::join!(send(&service, &session, "echo"), async {
        tokio::time::timeout(std::time::Duration::from_secs(5), updates.recv())
            .await
            .expect("asked promptly")
            .expect("notification");
        let pending = service.pending_approvals(&session).expect("list");
        assert_eq!(pending.len(), 1);
        let request = &pending[0];
        assert_eq!(request.name, "plugin_echo");
        assert_eq!(request.arguments, serde_json::json!({}));
        assert!(request.identity.starts_with("plugin:plugin_echo:"));
        service
            .resolve_approval(&session, request.id, true, "local controller")
            .expect("record single decision");
        assert!(
            service
                .pending_approvals(&session)
                .expect("list after resolution")
                .is_empty()
        );
        assert!(
            service
                .resolve_approval(&session, request.id, true, "local controller")
                .is_err()
        );
    });
    assert!(echo_finished(&events, false));
}

#[tokio::test]
async fn invocation_approval_without_a_responder_does_not_run() {
    let service = interactive_echo();
    let session = service.start_session(None).await.expect("session");
    let events = send(&service, &session, "echo").await;
    assert!(echo_finished(&events, true));
    assert!(
        service
            .pending_approvals(&session)
            .expect("list")
            .is_empty()
    );
}

#[tokio::test]
async fn invocation_approval_closes_when_the_pending_session_policy_changes() {
    let service = interactive_echo();
    let session = service.start_session(None).await.expect("session");
    let mut updates = service.watch_approvals(&session).expect("local controller");
    let (events, ()) = tokio::join!(send(&service, &session, "echo"), async {
        tokio::time::timeout(std::time::Duration::from_secs(5), updates.recv())
            .await
            .expect("notification timeout")
            .expect("notification");
        service
            .set_approval_rule(Some(&session), "plugin_echo", false, false)
            .await
            .expect("explicit session deny");
    });
    assert!(echo_finished(&events, true));
    assert!(
        service
            .pending_approvals(&session)
            .expect("list")
            .is_empty()
    );
}

#[tokio::test]
async fn invocation_approval_checks_current_policy_after_the_grant_before_admission() {
    use crate::runtime::authorization::ExecutionPolicy;
    use crate::service::approvals::SessionPolicy;
    let service = interactive_echo();
    let key = service.start_session(None).await.expect("session");
    let (sid, _, _) = service.require_record(&key).expect("session");
    let snapshot = service.configuration.active();
    let profile = snapshot.default_profile();
    let (_, ids) = service
        .registered_tools(&service.tool_selection_for(Some(&key)), Some(&key), profile)
        .expect("registered tools");
    let policy = SessionPolicy::new(
        service.approval_rules.clone(),
        service.activity.clone(),
        ids,
        profile.id.clone(),
        snapshot.revision(),
        None,
    );
    let mut updates = service.watch_approvals(&key).expect("controller");
    let call = norte::ToolCallPart {
        call_id: CallId::new(),
        name: norte::ToolName::new("plugin_echo").expect("name"),
        arguments: serde_json::json!({}),
        continuity: None,
    };
    let (claim, ()) = tokio::join!(policy.prepare(sid, 1, &call), async {
        updates.recv().await.expect("notification");
        let requests = service.pending_approvals(&key).expect("list");
        service
            .resolve_approval(&key, requests[0].id, true, "local controller")
            .expect("resolve");
    });
    let claim = claim.expect("consent");
    service
        .set_approval_rule(Some(&key), "plugin_echo", false, false)
        .await
        .expect("deny");
    assert!(claim(sid, 1, &call).is_err());
}

#[tokio::test]
async fn configured_deny_is_not_overridden_by_a_session_allow() {
    let mut config = config();
    config.approvals.deny.push("read".to_owned());
    let service = service_with(config);
    let key = service.start_session(None).await.expect("session");
    service
        .set_approval_rule(Some(&key), "read", true, false)
        .await
        .expect("remember session preference");
    let read = service
        .tool_rules(Some(&key))
        .into_iter()
        .find(|s| s.name == "read")
        .expect("entry");
    assert_eq!((read.allowed, read.scope), (false, RuleScope::Global));
}

#[tokio::test]
async fn custom_agent_child_keeps_the_instance_prompt_and_cannot_regain_tools() {
    use norte_code_config::{AgentPatch, AgentSelection};
    let mut base = config();
    base.delegates = vec![base.id.clone(), "alternate".into()];
    let mut alternate = base.clone();
    alternate.id = "alternate".into();
    let service = service_with(base.clone()).with_agent_profiles(
        [
            (base.id.clone(), base.clone()),
            (alternate.id.clone(), alternate),
        ]
        .into(),
    );
    let patch: AgentPatch =
        serde_json::from_str(r#"{"system_prompt":"instance only","tools":{"enabled":["read"]}}"#)
            .expect("patch");
    let key = service
        .start_defined_session(
            &base.id,
            AgentSelection::Override(Box::new(patch)),
            None,
            None,
            None,
        )
        .await
        .expect("custom");
    let child = service
        .subagent_settings(&key, Some(&base.id))
        .expect("same authority");
    assert_eq!(child.system_prompt, "instance only");
    assert!(child.tool_selection.allows("read"));
    assert!(!child.tool_selection.allows("write"));
    assert!(service.subagent_settings(&key, Some("alternate")).is_err());
}

#[tokio::test]
async fn scoped_tool_policy_reports_the_authority_and_does_not_replace_host_ceiling() {
    use crate::service::{ApprovalDecision, ApprovalSource};
    use norte_code_config::{ScopedToolPolicy, ToolCeiling};
    let service = service();
    service
        .configuration
        .edit(|state| {
            state.set_tool_policy(Arc::new(ScopedToolPolicy {
                host: ToolCeiling {
                    only: Some(vec![
                        "read".to_owned(),
                        "grep".to_owned(),
                        "manage_jobs".to_owned(),
                    ]),
                    deny: vec!["manage_jobs".to_owned()],
                    ..ToolCeiling::default()
                },
                workspace: ToolCeiling {
                    ask: vec!["read".to_owned()],
                    deny: vec!["grep".to_owned()],
                    ..ToolCeiling::default()
                },
            }));
            Ok(())
        })
        .expect("publish");
    let key = service.start_session(None).await.expect("session");
    service
        .set_approval_rule(Some(&key), "grep", true, false)
        .await
        .expect("session preference");
    let view = service.tool_rules(Some(&key));
    for (name, decision, source) in [
        ("read", ApprovalDecision::Ask, ApprovalSource::Workspace),
        ("grep", ApprovalDecision::Deny, ApprovalSource::Workspace),
        ("manage_jobs", ApprovalDecision::Deny, ApprovalSource::Host),
        ("write", ApprovalDecision::Deny, ApprovalSource::Host),
    ] {
        let rule = view
            .iter()
            .find(|e| e.name == name)
            .expect("registered tool")
            .evaluation;
        assert_eq!((rule.decision, rule.source), (decision, source));
    }
}

#[tokio::test]
async fn scoped_tool_policy_turn_restriction_expires_with_its_exact_admission() {
    use crate::service::{ApprovalDecision, ApprovalSource, TurnRestriction};
    let service = service();
    let key = service.start_session(None).await.expect("session");
    let admission = service.turns.try_admit(&key).expect("admitted");
    admission.start(7);
    let name = norte::ToolName::new("manage_jobs").expect("name");
    service
        .restrict_active_turn(&key, 7, &name, None, TurnRestriction::Deny)
        .expect("restrict exact turn");
    let current = || {
        service
            .tool_rules(Some(&key))
            .into_iter()
            .find(|entry| entry.name == "manage_jobs")
            .expect("registered")
            .evaluation
    };
    assert_eq!(
        (current().source, current().decision),
        (ApprovalSource::Turn, ApprovalDecision::Deny)
    );
    drop(admission);
    let next = service.turns.try_admit(&key).expect("successor");
    next.start(8);
    assert_eq!(current().decision, ApprovalDecision::Allow);
}

#[tokio::test]
async fn final_claim_checks_the_connection_that_answered_not_just_the_allow_bit() {
    use crate::runtime::authorization::ExecutionPolicy;
    use crate::service::approvals::SessionPolicy;
    use std::sync::atomic::{AtomicBool, Ordering};
    let service = interactive_echo();
    let key = service.start_session(None).await.expect("session");
    let (sid, _, _) = service.require_record(&key).expect("known session");
    let state = service.configuration.active();
    let profile = state.default_profile();
    let (_, ids) = service
        .registered_tools(&service.tool_selection_for(Some(&key)), Some(&key), profile)
        .expect("registered inert tools");
    let policy = SessionPolicy::new(
        service.approval_rules.clone(),
        service.activity.clone(),
        ids,
        profile.id.clone(),
        state.revision(),
        None,
    );
    let call = norte::ToolCallPart {
        call_id: CallId::new(),
        name: norte::ToolName::new("plugin_echo").unwrap(),
        arguments: serde_json::json!({}),
        continuity: None,
    };
    let mut notices = service.watch_approvals(&key).expect("controller");
    let live = Arc::new(AtomicBool::new(true));
    let actor = live.clone();
    let (prepared, ()) = tokio::join!(policy.prepare(sid, 1, &call), async {
        notices.recv().await.expect("pending");
        let pending = service.pending_approvals(&key).unwrap();
        for allow in [false, true] {
            assert!(
                service
                    .resolve_approval_with_lease(
                        &key,
                        pending[0].id,
                        allow,
                        "stale",
                        Some(Arc::new(|| false)),
                    )
                    .is_err()
            );
            assert_eq!(
                service.pending_approvals(&key).unwrap()[0].id,
                pending[0].id
            );
        }
        service
            .resolve_approval_with_lease(
                &key,
                pending[0].id,
                true,
                "controller",
                Some(Arc::new(move || actor.load(Ordering::SeqCst))),
            )
            .unwrap();
    });
    live.store(false, Ordering::SeqCst);
    assert!(prepared.expect("initial decision")(sid, 1, &call).is_err());
}

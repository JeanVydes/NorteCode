//! Observe actual requests through the service and model port, without a provider account.
use super::super::*;
use norte_code_config::ServiceConfig;
mod empty_tools;
mod plugin_reload;

#[tokio::test]
async fn session_info_resolves_live_profile_without_hiding_stale_or_pinned_routes() {
    let service = service();
    let key = service.start_session(Some("current".into())).await.unwrap();
    let pinned = service.start_session(Some("pinned".into())).await.unwrap();
    service
        .sessions
        .require_mut(&pinned, |record| {
            record.durable.model_selection = norte_code_core::session_stats::ModelSelection::Pinned;
            record.durable.reasoning = Some(ProtocolReasoning::Disabled);
        })
        .unwrap();
    let prefix = SessionKey::new(key.as_str().chars().take(8).collect::<String>());
    assert!(matches!(
        service.session_info(&prefix),
        Err(ServiceError::UnknownSession(_))
    ));
    let base = service.configuration.active();
    let mut profile = base.default_profile().clone();
    profile.default_provider = Some("test".into());
    profile.default_model = Some("other".into());
    service
        .activate_config(&base, candidate(profile), catalog())
        .unwrap();
    let live = service.session_info(&key).unwrap();
    assert_eq!(live.session, key);
    assert_eq!(live.title.as_deref(), Some("current"));
    assert_eq!(live.provider.as_deref(), Some("test"));
    assert_eq!(live.model.as_deref(), Some("other"));
    assert_eq!(live.reasoning, None);
    let exact = service.session_info(&pinned).unwrap();
    assert_eq!(exact.model.as_deref(), Some("scripted"));
    assert_eq!(exact.reasoning, Some(ProtocolReasoning::Disabled));
    service
        .sessions
        .require_mut(&key, |record| {
            record.durable.agent_profile = Some("retired".into());
        })
        .unwrap();
    assert!(
        matches!(service.session_info(&key),Err(ServiceError::UnknownProfile(id)) if id=="retired")
    );
}

fn candidate(profile: Config) -> ServiceConfig {
    ServiceConfig {
        default_agent: profile.id.clone(),
        agents: vec![profile],
        ..ServiceConfig::default()
    }
}

#[tokio::test]
async fn a_failed_or_stale_candidate_leaves_the_entire_active_revision_unchanged() {
    let service = service();
    let base = service.configuration.active();
    let mut profile = base.default_profile().clone();
    profile.max_iterations = Some(7);
    profile.tools.disabled.push("grep".into());
    let mut bad = profile.clone();
    bad.default_provider = Some("missing".into());
    bad.default_model = Some("not-available".into());
    assert!(
        service
            .activate_config(&base, candidate(bad), catalog())
            .is_err()
    );
    assert!(Arc::ptr_eq(&base, &service.configuration.active()));
    let result = service
        .activate_config(&base, candidate(profile.clone()), catalog())
        .expect("one revision");
    let new = service.configuration.active();
    assert_eq!(result.revision, base.revision() + 1);
    assert_eq!(new.default_profile().max_iterations, Some(7));
    assert!(
        !base
            .default_profile()
            .tools
            .disabled
            .contains(&"grep".to_owned())
    );
    assert!(
        service
            .activate_config(&base, candidate(profile), catalog())
            .is_err()
    );
    assert!(Arc::ptr_eq(&new, &service.configuration.active()));
}

struct Routes {
    first: Arc<ScriptedModel>,
    next: Arc<ScriptedModel>,
}
impl ModelFactory for Routes {
    fn build(
        &self,
        spec: &ModelSpec,
        _: &GenerationCapabilities,
    ) -> Result<Arc<dyn Model>, ServiceError> {
        if spec.model == "other" {
            Ok(self.next.clone())
        } else {
            Ok(self.first.clone())
        }
    }
}

#[tokio::test]
async fn a_reload_between_tool_rounds_changes_the_next_model_request_not_the_past() {
    let probe = |id: &str| {
        ScriptedModel::new(ModelRef::new(
            ProviderId::new("test").unwrap(),
            ModelId::new(id).unwrap(),
        ))
    };
    let first = Arc::new(probe("scripted").turn_tool_call(
        CallId::new(),
        "manage_jobs",
        &serde_json::json!({}),
    ));
    let next = Arc::new(probe("other").turn_text("second route"));
    let pause = Arc::new(PauseBeforeTool::default());
    let service = Arc::new(
        Service::new(
            config(),
            catalog(),
            Some(spec("scripted")),
            Arc::new(Routes {
                first: first.clone(),
                next: next.clone(),
            }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "original",
        )
        .expect("host")
        .with_interceptor(pause.clone()),
    );
    let key = service.start_session(None).await.expect("session");
    let mut events = service
        .start_turn(
            1,
            Some(key.clone()),
            Some("original input".into()),
            vec![],
            None,
            false,
        )
        .await
        .expect("turn");
    wait_for_tool_pause(&pause).await;
    let base = service.configuration.active();
    let mut profile = base.default_profile().clone();
    profile.default_provider = Some("test".into());
    profile.default_model = Some("other".into());
    profile.system_prompt = Some("only for new sessions".into());
    profile.tools.disabled = vec!["manage_jobs".into()];
    service
        .activate_config(&base, candidate(profile), catalog())
        .expect("activate");
    pause.release.notify_one();
    let mut finished = false;
    while let Some(event) = tokio::time::timeout(Duration::from_secs(5), events.next())
        .await
        .expect("turn makes progress")
    {
        if let ServerEventKind::TurnFinished(done) = event.kind {
            finished = done.committed;
        }
    }
    assert!(finished);
    let old = first.requests();
    let new = next.requests();
    assert_eq!((old.len(), new.len()), (1, 1));
    assert!(
        old[0]
            .tools
            .iter()
            .any(|t| t.name.as_str() == "manage_jobs")
    );
    assert!(
        !new[0]
            .tools
            .iter()
            .any(|t| t.name.as_str() == "manage_jobs")
    );
    assert_eq!(new[0].params.max_output_tokens, Some(200));
    assert_eq!(new[0].messages.first(), old[0].messages.first());
    assert_eq!(user_texts(&old[0]), user_texts(&new[0]));
    assert_eq!(service.session_spec(&key).unwrap().model, "other");
}

#[tokio::test]
async fn explicit_prompt_transition_reopens_without_rewriting_any_historical_node() {
    let dir = std::env::temp_dir().join(format!("norte-prompt-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("temporary directory");
    let path = dir.join("prompt.db");
    let script = |reply: &str| {
        Arc::new(
            ScriptedModel::new(ModelRef::new(
                ProviderId::new("test").unwrap(),
                ModelId::new("scripted").unwrap(),
            ))
            .turn_text(reply),
        )
    };
    let old = script("first");
    let (store, service) = sqlite_service(&path, old.clone()).await;
    let key = service.start_session(None).await.expect("session");
    send(&service, &key, "first user message").await;
    let id = service.require_record(&key).expect("session").0;
    let history = service
        .store
        .history(service.store.load(id).await.unwrap().head)
        .await
        .unwrap();
    let base = service.configuration.active();
    let mut config = base.default_profile().clone();
    config.default_provider = Some("test".into());
    config.default_model = Some("scripted".into());
    config.system_prompt = Some("new instructions by explicit choice".into());
    let active = service
        .activate_config(&base, candidate(config), catalog())
        .expect("activate")
        .revision;
    assert!(
        service
            .apply_session_prompt(&key, base.revision())
            .await
            .is_err()
    );
    let receipt = service
        .apply_session_prompt(&key, active)
        .await
        .expect("explicit activation");
    assert_eq!(receipt.after_turn, 1);
    assert_eq!(
        service.apply_session_prompt(&key, active).await.unwrap(),
        receipt
    );
    assert_eq!(
        service
            .store
            .history(service.store.load(id).await.unwrap().head)
            .await
            .unwrap(),
        history
    );
    assert!(
        !serde_json::to_string(&receipt)
            .unwrap()
            .contains("instructions")
    );
    drop(service);
    drop(store);
    let new = script("second");
    let (store, reopened) = sqlite_service(&path, new.clone()).await;
    send(&reopened, &key, "next user message").await;
    let requests = new.requests();
    let prompts = requests[0]
        .messages
        .iter()
        .filter(|m| m.role == Role::System)
        .map(Message::text)
        .collect::<Vec<_>>();
    assert_eq!(prompts, ["new instructions by explicit choice"]);
    assert_eq!(
        user_texts(&requests[0]),
        ["first user message", "next user message"]
    );
    assert_eq!(old.requests()[0].messages.first(), history.first());
    drop(reopened);
    drop(store);
    std::fs::remove_dir_all(&dir).expect("fixture cleanup");
}

/// Unknown versions and missing binding blobs are not the absence of a binding.
/// The host isolates the damaged row rather than reopening it as the base profile.
#[tokio::test]
async fn missing_or_unknown_agent_bindings_never_fall_back_to_base_on_reopen() {
    for missing in [true, false] {
        let store = Arc::new(InMemoryStore::new());
        let blobs = Arc::new(InMemoryBlobStore::new());
        let directory = Arc::new(InMemoryDirectory::new());
        let factory = Arc::new(ScriptedFactory {
            model: Arc::new(ScriptedModel::new(ModelRef::new(
                ProviderId::new("test").unwrap(),
                ModelId::new("scripted").unwrap(),
            ))),
        });
        let open = || {
            Service::with_directory(
                config(),
                catalog(),
                Some(spec("scripted")),
                factory.clone(),
                store.clone(),
                blobs.clone(),
                directory.clone(),
                "system",
            )
        };
        let first = open().await.expect("new host");
        let key = first.start_session(None).await.expect("fixture");
        drop(first);
        let mut record = directory
            .sessions()
            .await
            .unwrap()
            .pop()
            .expect("stored fixture");
        let content = b"{\"version\":\"future\"}";
        let reference = if missing {
            norte::BlobId::of(content)
        } else {
            blobs.put(content).await.unwrap()
        };
        record.stats.as_mut().expect("stats").agent_binding = Some(reference);
        directory.save_session(&record).await.unwrap();
        let reopened = open()
            .await
            .expect("the damaged row does not disable the host");
        assert!(reopened.resolve_key(&key).is_err());
        assert!(reopened.stored_agent_profile(&key).is_none());
        assert!(reopened.rename(&key, "changed").await.is_err());
        assert_eq!(
            directory.sessions().await.unwrap()[0]
                .stats
                .as_ref()
                .unwrap()
                .agent_binding,
            Some(reference),
            "no destructive repair"
        );
    }
}

mod scoped_dispatch;

mod fixed_queue;

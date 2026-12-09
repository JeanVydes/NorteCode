use super::super::*;

#[tokio::test]

async fn a_reload_applies_a_good_config_and_discards_a_bad_one() {
    let (service, _model) = scripted_service(spec("scripted"), &["hello"]);
    let dir = std::env::temp_dir().join(format!("norte-reload-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("dir");
    let path = dir.join("config.json");
    std::fs::write(&path, r#"{"max_iterations":7}"#).expect("write");
    service.set_config_path(Some(path.clone()));

    let reloaded = service.reload_config().expect("a valid config reloads");
    assert_eq!(reloaded.config.max_iterations, Some(7));
    assert_eq!(service.config().max_iterations, Some(7));

    // A file that does not parse leaves the service on the config it had.
    std::fs::write(&path, "{ not json").expect("write");
    let error = service
        .reload_config()
        .expect_err("a broken file is refused");
    assert!(
        matches!(error, ServiceError::Config(_)),
        "the failure names the config: {error:?}"
    );
    assert_eq!(
        service.config().max_iterations,
        Some(7),
        "the last good config stays in force"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]

async fn missing_model_errors_reveal_invalid_configured_provider_or_model() {
    let (service, _) = persistent_service_with_config(config(), scripted_model()).await;
    let key = service
        .start_session(None)
        .await
        .expect("registered session");
    let mut profile = service.config();
    profile.default_provider = Some("missing-provider".to_owned());
    profile.default_model = Some("missing-model".to_owned());
    service
        .profiles
        .replace(profile.clone(), service.profiles.snapshot());
    assert!(matches!(
        service.missing_model_error_for_session(&key),
        ServiceError::UnknownProvider(provider) if provider == "missing-provider"
    ));
    profile.default_provider = Some("test".to_owned());
    service
        .profiles
        .replace(profile, service.profiles.snapshot());
    assert!(matches!(
        service.missing_model_error_for_session(&key),
        ServiceError::UnknownModel { provider, model }
            if provider == "test" && model == "missing-model"
    ));
}
#[tokio::test]

async fn missing_model_errors_explain_an_unconfigured_default() {
    let (service, _) = persistent_service_with_config(config(), scripted_model()).await;
    let key = service
        .start_session(None)
        .await
        .expect("registered session");
    assert_eq!(
        service.missing_model_error_for_session(&key).to_string(),
        "no model is configured; choose one from the Models page or create a session with `/new`"
    );
}
#[tokio::test]

async fn models_are_listed_with_their_catalogue_limits() {
    let service = service();
    let events = drain(&service, ClientRequestKind::ListModels).await;
    let ServerEventKind::ModelList(ModelList { models }) = &events[0].kind else {
        panic!("expected a model list");
    };
    assert_eq!(models.len(), 2);
    let scripted = models
        .iter()
        .find(|model| model.model == "scripted")
        .expect("scripted");
    assert_eq!(scripted.max_context, Some(1000));
    assert_eq!(scripted.max_output, Some(100));
    assert!(scripted.tools);
}
#[test]

fn reasoning_settings_are_checked_against_the_model() {
    let capabilities = ReasoningCapability {
        supported: true,
        can_disable: true,
        efforts: BTreeSet::from([
            ReasoningEffort::Low,
            ReasoningEffort::Medium,
            ReasoningEffort::High,
            ReasoningEffort::XHigh,
            ReasoningEffort::Max,
        ]),
        supports_budget: true,
        max_budget: Some(4096),
    };
    let automatic = serde_json::json!("auto");

    assert_eq!(
        resolve_reasoning(
            Some(&ProtocolReasoning::Effort {
                effort: "medium".to_owned()
            }),
            &automatic,
            &capabilities
        )
        .expect("medium is declared"),
        ReasoningRequest::Effort(ReasoningEffort::Medium)
    );
    assert_eq!(
        resolve_reasoning(
            Some(&ProtocolReasoning::Effort {
                effort: "xhigh".to_owned()
            }),
            &automatic,
            &capabilities
        )
        .expect("xhigh is declared"),
        ReasoningRequest::Effort(ReasoningEffort::XHigh)
    );
    assert_eq!(
        resolve_reasoning(
            Some(&ProtocolReasoning::Effort {
                effort: "max".to_owned()
            }),
            &automatic,
            &capabilities
        )
        .expect("max is declared"),
        ReasoningRequest::Effort(ReasoningEffort::Max)
    );
    let without_top = ReasoningCapability {
        efforts: BTreeSet::from([
            ReasoningEffort::Low,
            ReasoningEffort::Medium,
            ReasoningEffort::High,
        ]),
        ..capabilities.clone()
    };
    assert!(
        resolve_reasoning(
            Some(&ProtocolReasoning::Effort {
                effort: "max".to_owned()
            }),
            &automatic,
            &without_top
        )
        .is_err()
    );
    assert!(
        resolve_reasoning(
            Some(&ProtocolReasoning::Effort {
                effort: "x".to_owned()
            }),
            &automatic,
            &capabilities
        )
        .is_err()
    );
    assert!(
        resolve_reasoning(
            Some(&ProtocolReasoning::Budget { tokens: 5000 }),
            &automatic,
            &capabilities
        )
        .is_err()
    );
    assert_eq!(
        resolve_reasoning(
            Some(&ProtocolReasoning::Budget { tokens: 1024 }),
            &automatic,
            &capabilities
        )
        .expect("a budget under the cap"),
        ReasoningRequest::Budget(1024)
    );
}
#[tokio::test]

async fn a_model_switch_rejects_an_incompatible_reasoning_override() {
    let (service, _) = scripted_service(spec("scripted"), &[]);
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created
        .first()
        .and_then(|event| event.session.clone())
        .expect("session");
    drain(
        &service,
        ClientRequestKind::SetReasoning {
            session: key.clone(),
            scope: ReasoningScope::Session,
            reasoning: ProtocolReasoning::Effort {
                effort: "high".to_owned(),
            },
        },
    )
    .await;

    let result = service
        .submit(ClientRequest {
            request_id: 7,
            kind: ClientRequestKind::SetModel {
                session: key,
                provider: "test".to_owned(),
                model: "other".to_owned(),
            },
        })
        .await;
    assert!(matches!(result, Err(ServiceError::Reasoning(_))));
}
#[tokio::test]

/// An interceptor that lets `after` consults through and stops the next one.
///
/// The first consult of a turn runs before the input is appended, when the
/// session is still idle; stopping there leaves it idle, which is not what most
/// of these tests are about. `nth(2)` stops on the consult that follows
/// `append_turn`, when the turn is already `Streaming`: the leftover this file
/// asserts the host settles.
async fn a_model_switch_and_a_compaction_at_the_same_boundary_are_both_reported() {
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn(vec![
                norte::StreamEvent::Usage(usage(100, 10, Some(0.01))),
                norte::StreamEvent::TextDelta {
                    index: 0,
                    text: "first".to_owned(),
                },
                norte::StreamEvent::Finish(FinishReason::Stop),
            ])
            .turn_text("the user asked for a first answer"),
    );
    let mut config = config();
    config.compaction.threshold = 0.1;
    config.compaction.keep_recent = 1;
    let (service, _store) = persistent_service_with_config(config, model).await;
    let first = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "first".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let key = first
        .iter()
        .find_map(|event| event.session.clone())
        .expect("session");

    // The second turn grows the history past the threshold. Its compaction at
    // the end of the turn cannot summarise, so the history stays long and the
    // next boundary compacts.
    drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key.clone()),
            text: "second".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;

    // The next boundary applies a queued switch and compacts.
    {
        service
            .sessions
            .edit(&key, |record| {
                record.durable.pending_model = Some(norte_code_core::pending_model::PendingModel {
                    provider: "test".to_owned(),
                    model: "other".to_owned(),
                });
            })
            .expect("record");
    }
    let second = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key.clone()),
            text: "third".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;

    let changed = second.iter().any(|event| {
        matches!(
            event.kind,
            ServerEventKind::ModelChanged(ModelChanged { .. })
        )
    });
    let compacted = second.iter().any(|event| {
        matches!(
            event.kind,
            ServerEventKind::CompactionStarted(CompactionStarted { .. })
        )
    });
    assert!(compacted, "the boundary compacted");
    assert!(changed, "and the queued switch was reported too");
}
#[tokio::test]

async fn vendor_extensions_reach_the_model_request() {
    let mut config = config();
    config.extensions.insert(
        "openai.chat:provider.order".to_owned(),
        serde_json::json!(["deepinfra"]),
    );
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn_text("ok"));
    let seen = Arc::clone(&model);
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
    drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "hello".to_owned(),
            attachments: Vec::new(),
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;
    let requests = seen.requests();
    let extension_key: VendorExtensionKey = "openai.chat:provider.order"
        .parse()
        .expect("vendor extension key");
    assert_eq!(
        requests[0].extensions[&extension_key],
        serde_json::json!(["deepinfra"])
    );
}
#[tokio::test]

async fn a_message_with_an_attachment_carries_the_image_to_the_model() {
    // The end of the paste path. A client pastes a file, the draft carries its
    // path, and the message the model is asked about has to hold the image as a
    // part of the same message: not a second one, and not a path the model
    // would have to go and open.
    let dir = std::env::temp_dir().join(format!("norte-attach-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let photo = dir.join("photo.png");
    // A one-pixel PNG: small, real, and enough for the part to be built.
    std::fs::write(&photo, ONE_PIXEL_PNG).expect("png");

    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn_tool_call(call, "read", &serde_json::json!({ "path": "x" }))
            .turn_text("ok"),
    );
    let (service, _store) = persistent_service(model).await;
    let created = drain(&service, ClientRequestKind::CreateSession { title: None }).await;
    let key = created
        .first()
        .and_then(|event| event.session.clone())
        .expect("session");

    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: Some(key),
            text: "what is in this picture?".to_owned(),
            attachments: vec![norte_code_wire::Attachment {
                path: photo.display().to_string(),
                blob: None,
                mime: "image/png".to_owned(),
                name: "photo.png".to_owned(),
                duration_ms: None,
                transcript: None,
            }],
            reasoning: None,
            output: Vec::new(),
            response_format: None,
            metadata: None,
            replay: false,
        },
    )
    .await;

    // The turn ran: the proof is that it did not stop with an error about the
    // attachment. A part the service could not read would come back as one.
    assert!(
        !events.iter().any(|event| matches!(
            &event.kind,
            ServerEventKind::Error (ErrorEvent { message, .. }) if message.contains("attachment")
        )),
        "the attachment was accepted: {:?}",
        events.iter().map(|event| &event.kind).collect::<Vec<_>>()
    );

    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]

async fn a_steer_with_media_the_model_cannot_take_is_refused_before_it_waits() {
    // The refusal comes while there is still nothing queued: a steer that
    // waits behind the turn with a part the model can never take would fail
    // the request it joins and poison the session's history.
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let call = CallId::new();
    let model = Arc::new(
        ScriptedModel::new(reference)
            .turn_tool_call(call, "todo", &serde_json::json!({"todos": []}))
            .turn_text("done."),
    );
    let (service, key, gate, stream) =
        parked_before_a_tool(spec("scripted"), Arc::clone(&model)).await;
    let outcome = service
        .steer_input(
            9,
            &key,
            "t-photo",
            "look at this".to_owned(),
            vec![norte_code_wire::Attachment {
                path: "photo.png".to_owned(),
                blob: None,
                mime: "image/png".to_owned(),
                name: "photo.png".to_owned(),
                duration_ms: None,
                transcript: None,
            }],
        )
        .await;
    let error = outcome.expect_err("the steer is refused");
    assert!(
        error.to_string().contains("does not accept Image"),
        "{error}"
    );
    assert!(error.to_string().contains("`photo.png`"), "{error}");
    assert!(
        service
            .sessions
            .read(&key, |record| record.live.pending_steers.clone())
            .expect("record")
            .is_empty(),
        "nothing was queued"
    );
    assert!(
        release_and_finish(&gate, stream).await,
        "the parked turn goes on unaffected"
    );
}
#[tokio::test]

async fn a_plugin_tool_effect_reaches_the_next_model_request() {
    let (service, model) = plugin_message_service(true);
    let events = drain(
        &service,
        ClientRequestKind::SendMessage {
            session: None,
            text: "work".to_owned(),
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
        &event.kind,
        ServerEventKind::PluginMessageInjected(PluginMessageInjected { .. })
    )));
    assert!(events.iter().any(|event| matches!(
        &event.kind,
        ServerEventKind::ToolFinished (ToolFinishedEvent { output: Some(output), .. })
            if !output.contains("norte_code.host_effects")
    )));
    let requests = model.requests();
    assert_eq!(requests.len(), 2);
    assert!(user_texts(&requests[1]).contains(&"from plugin".to_owned()));
    let visible_text = requests[1]
        .messages
        .iter()
        .flat_map(|message| &message.parts)
        .filter_map(norte::Part::as_text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!visible_text.contains("norte_code.host_effects"));

    let key = events
        .iter()
        .find_map(|event| event.session.clone())
        .expect("session");
    let inventory = service.session_artifacts(&key).await.expect("artifacts");
    assert_eq!(inventory.len(), 1);
    let item = &inventory[0];
    assert!(
        matches!(&item.origin, norte_code_wire::ArtifactOrigin::Plugin { plugin_id, .. } if plugin_id.as_str() == "browser")
    );
    let (bytes, mime) = service
        .session_artifact_bytes(&key, item.id.as_str())
        .await
        .expect("read artifact")
        .expect("artifact");
    assert_eq!(bytes, b"browser capture fixture");
    assert_eq!(mime, "image/png");
    assert!(
        !serde_json::to_string(&requests[1].messages)
            .expect("request JSON")
            .contains("norte-code/plugin-artifact")
    );

    let history = service
        .session_history_with_provenance(&key)
        .await
        .expect("history");
    assert!(history.iter().any(|(_, _, _, text, _, provenance, _)| {
        text == "from plugin"
            && provenance
                .as_ref()
                .and_then(|value| value.get("plugin_id"))
                .and_then(serde_json::Value::as_str)
                == Some("browser")
    }));
}
#[tokio::test]

async fn too_many_subagents_is_an_error_the_model_reads() {
    // The cap is a semaphore, not a queue: past it, the call is an error
    // the model reads rather than a run queued behind an unbounded fan-out.
    use super::super::super::subagents::SubagentTool;
    let reference = ModelRef::new(
        ProviderId::new("test").expect("provider"),
        ModelId::new("scripted").expect("model"),
    );
    let model = Arc::new(ScriptedModel::new(reference).turn_text("slow"));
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
    let runner = service
        .subagent_runner
        .read()
        .unwrap()
        .clone()
        .expect("runner");
    let tool = SubagentTool::new(
        runner,
        Arc::clone(&service.jobs),
        Arc::clone(&service.steering),
        Arc::clone(&service.detaches),
        Arc::new(std::sync::RwLock::new(None)),
        1,
    );
    // Take the one slot.
    assert!(tool.gate_for_test().acquire().is_ok());
    // The next one is an error, not a queue.
    let error = tool.gate_for_test().acquire().expect_err("capped");
    assert!(
        error.contains("too many subagents"),
        "the error names the cap: {error}"
    );
}
#[tokio::test]

/// With no provider from either source, the error says what to do and does
/// not blame a file the plugin could have replaced.
async fn a_plugin_offered_model_resolves_without_the_files() {
    let plugin_providers: norte_code_wire::catalog::Providers = serde_json::from_str(
        r#"{
            "providers": {
                "plugin": {
                    "name": "Plugin",
                    "environment_keys": ["PATH"],
                    "wires": [
                        {"api": "https://plugin.invalid/v1", "schema": "openai"}
                    ]
                }
            }
        }"#,
    )
    .expect("plugin providers");
    let plugin_models: norte_code_wire::catalog::Models = serde_json::from_str(
        r#"{
            "models": [
                {
                    "id": "injected",
                    "provider_id": "plugin",
                    "name": "Injected",
                    "supported_params": ["tools"],
                    "modalities": {"input": ["text"], "output": ["text"]},
                    "limit": {"context": 4000, "output": 400}
                }
            ]
        }"#,
    )
    .expect("plugin models");

    let empty = Arc::new(Catalog::default());
    let service = Arc::new(
        Service::new(
            config(),
            empty,
            None,
            Arc::new(ScriptedFactory {
                model: Arc::new(ScriptedModel::new(ModelRef::new(
                    ProviderId::new("test").expect("provider"),
                    ModelId::new("scripted").expect("model"),
                ))),
            }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    service.set_plugin_catalogue(plugin_providers, plugin_models);

    let key = service.create_session(None).await.expect("session");
    let events = drain(
        &service,
        ClientRequestKind::SetModel {
            session: key,
            provider: "plugin".to_owned(),
            model: "injected".to_owned(),
        },
    )
    .await;

    assert!(
        events.iter().any(|event| matches!(
            &event.kind,
            ServerEventKind::ModelChanged (ModelChanged { provider, model })
                if provider == "plugin" && model == "injected"
        )),
        "a plugin-provided model must resolve: {events:?}"
    );
}
#[tokio::test]

/// A rewind that removes a turn containing a tool call proceeds instead of
/// refusing forever: no tool declares its side effects yet, so the old rule
/// blocked every rewind that crossed a call and nothing was ever reported.
async fn an_empty_catalogue_names_the_setup_step() {
    let service = Arc::new(
        Service::new(
            config(),
            Arc::new(Catalog::default()),
            None,
            Arc::new(ScriptedFactory {
                model: Arc::new(ScriptedModel::new(ModelRef::new(
                    ProviderId::new("test").expect("provider"),
                    ModelId::new("scripted").expect("model"),
                ))),
            }),
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    let error = service
        .default_spec_for(
            &service.config(),
            &service.catalog_with_plugins(),
            "missing",
            "whatever",
        )
        .expect_err("no provider");
    let text = error.to_string();
    assert!(text.contains("providers.json"), "{text}");
    assert!(text.contains("plugin"), "{text}");
}

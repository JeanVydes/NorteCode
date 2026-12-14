//! Withdrawal during a callback must prevent the next effect; an already held public label is not a lease.
use super::*;
use norte_code_plugin_api::{
    ActionContribution, CommandName, CommandSpec, ExtensionError, PluginCapability, PluginId,
    PluginManifest, SessionAction, SessionExtension, SessionOperations, StateValue,
};
use norte_code_plugin_host::{ExtensionPlugin, PluginHostAdapter, Plugins};
use tokio::sync::Notify;

#[derive(Default)]
struct Paused {
    reached: Notify,
    go: Notify,
}
struct Fixture(Arc<Paused>, bool);

#[path = "composition_snapshot.rs"]
mod composition_snapshot;
#[path = "summary_review.rs"]
mod summary_review;

struct Offer;
#[async_trait::async_trait]
impl SessionAction for Offer {
    async fn run(&self, _: &[String], _: &dyn SessionOperations) -> Result<String, ExtensionError> {
        Ok("Preview only".into())
    }
    async fn present(
        &self,
        args: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<norte_code_plugin_api::ActionOutput, ExtensionError> {
        Ok(norte_code_plugin_api::ActionOutput {
            message: self.run(args, ops).await?,
            actions: vec![norte_code_plugin_api::ActionOffer {
                label: "Save checkpoint".into(),
                command: CommandName::new("checkpoint-receipt").unwrap(),
                arguments: vec![],
            }],
            ..Default::default()
        })
    }
}

impl SessionExtension for Fixture {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = PluginManifest::new(PluginId::new("receipt"));
        manifest.capabilities.insert(PluginCapability::WriteState);
        if self.1 {
            manifest.capabilities.extend(summary_review::SUMMARY_CAPS);
        }
        manifest
    }
    fn actions(&self) -> Vec<ActionContribution> {
        vec![
            registration("checkpoint-receipt", self.0.clone()),
            registration("checkpoint-preview", Arc::new(Offer)),
        ]
    }
}
fn registration(name: &str, action: Arc<dyn SessionAction>) -> ActionContribution {
    ActionContribution {
        command: CommandSpec {
            name: CommandName::new(name).expect("valid command"),
            description: "Checkpoint test action".into(),
            arguments: vec![],
        },
        action,
    }
}

#[async_trait::async_trait]
impl SessionAction for Paused {
    async fn run(
        &self,
        _: &[String],
        ops: &dyn SessionOperations,
    ) -> Result<String, ExtensionError> {
        self.reached.notify_one();
        self.go.notified().await;
        let result = ops
            .compare_exchange(0, StateValue::new(1, b"private-bookmark".to_vec())?)
            .await?;
        Ok(format!("private rev {}", result.revision))
    }
}

fn host_with_fixture(pause: Arc<Paused>) -> NorteCodeRaepHost {
    host_with_scope(pause, false, false, plain_service())
}
fn host_with_scope(
    pause: Arc<Paused>,
    declare: bool,
    grant: bool,
    service: Arc<Service>,
) -> NorteCodeRaepHost {
    let mut plugins = Plugins::new();
    plugins.add(Box::new(ExtensionPlugin::new(&Fixture(pause, declare))));
    let adapter = PluginHostAdapter::new();
    adapter
        .try_install_plugins(
            Arc::new(plugins),
            &[],
            &norte_code_wire::plugin_manifest::CompositionPolicy::default(),
        )
        .expect("install");
    let mut cfg = named_profile("norte-code");
    cfg.plugins
        .entry(PluginId::new("receipt"))
        .or_default()
        .capabilities
        .insert(PluginCapability::WriteState);
    if grant {
        cfg.plugins
            .entry(PluginId::new("receipt"))
            .or_default()
            .capabilities
            .extend(summary_review::SUMMARY_CAPS);
    }
    let runtime = AgentRuntime::new(
        service,
        std::collections::BTreeMap::from([(cfg.id.clone(), cfg)]),
        "norte-code",
    )
    .expect("runtime");
    NorteCodeRaepHost::new(
        runtime,
        HostConfig {
            auth_token: Some("fixture-only".into()),
            ..Default::default()
        },
        Arc::new(MemoryReplayJournal::new(64 * 1024)),
    )
    .expect("host")
    .with_plugin_host(adapter)
    .expect("one registry")
}

fn command(session: &str) -> Envelope<Value> {
    run_frame(session, "checkpoint-receipt")
}
fn run_frame(session: &str, name: &str) -> Envelope<Value> {
    frame(
        session,
        ClientRequestKind::RunCommand {
            session: SessionKey::new(session),
            command: name.into(),
            arguments: vec![],
        },
    )
}
fn frame(session: &str, kind: ClientRequestKind) -> Envelope<Value> {
    let mut f = Envelope::new(
        FrameType::Extension("norte_code.command".into()),
        payload(norte_code_wire::ClientRequest {
            request_id: 1,
            kind,
        }),
        1,
    );
    f.session_id = session.into();
    set_frame_client_id(&mut f, "controller");
    f
}

async fn review(host: &NorteCodeRaepHost, session: &str) -> (FrameId, uuid::Uuid) {
    let mut frame = Envelope::new(
        standard(StandardFrameType::SessionAttach),
        json!({"agent_id":"norte-code","mode":"controller","takeover":true}),
        1,
    );
    frame.session_id = session.into();
    set_frame_client_id(&mut frame, "controller");
    let id = frame.id.clone();
    host.handle_stream(frame, "fixture-owner")
        .await
        .expect("attached");
    (
        id.clone(),
        host.enable_review(session, "fixture-owner", &id)
            .expect("private lease"),
    )
}

#[tokio::test]
async fn scoped_action_rechecks_controller_after_callback_and_keeps_result_private() {
    let paused = Arc::new(Paused::default());
    let host = host_with_fixture(paused.clone());
    let session = attach_session(&host).await;
    let (id, old) = review(&host, &session).await;
    let attempt = host.handle_controlled(command(&session), Some("fixture-owner"), Some(old));
    let withdraw = async {
        paused.reached.notified().await;
        host.detach_stream(&session, &id);
        paused.go.notify_one();
    };
    let (denied, ()) = Box::pin(tokio::time::timeout(
        std::time::Duration::from_secs(5),
        async { tokio::join!(attempt, withdraw) },
    ))
    .await
    .expect("action must reach the fixture before withdrawal");
    assert!(matches!(denied, Err(HostError::Forbidden)));
    let key = SessionKey::new(&session);
    let owner = PluginId::new("receipt");
    assert_eq!(
        host.service()
            .extension_state(&key, &owner)
            .unwrap()
            .revision,
        0
    );
    let (_, current) = review(&host, &session).await;
    let f = command(&session);
    let tip = host.replay_last_seq(&session).await.unwrap();
    paused.go.notify_one();
    let saved = host
        .handle_controlled(f.clone(), Some("fixture-owner"), Some(current))
        .await
        .expect("save once");
    assert_eq!(saved[0].reference.as_ref(), Some(&f.id));
    assert!(saved[0].seq.is_none());
    assert_eq!(saved[0].payload["message"], "private rev 1");
    assert_eq!(
        host.replay_last_seq(&session).await.unwrap(),
        tip,
        "no shared journal receipt"
    );
    assert!(matches!(
        host.handle_controlled(f, Some("fixture-owner"), Some(current))
            .await,
        Err(HostError::ResponseNotRetained)
    ));
    assert_eq!(
        host.service()
            .extension_state(&key, &owner)
            .unwrap()
            .revision,
        1
    );
}

#[tokio::test]
async fn controller_offers_require_an_explicit_choice_and_are_not_replayed() {
    let paused = Arc::new(Paused::default());
    let host = host_with_fixture(paused.clone());
    let session = attach_session(&host).await;
    let (_, proof) = review(&host, &session).await;
    let key = SessionKey::new(&session);
    let owner = PluginId::new("receipt");
    let tip = host.replay_last_seq(&session).await.unwrap();
    let preview = host
        .handle_controlled(
            run_frame(&session, "checkpoint-preview"),
            Some("fixture-owner"),
            Some(proof),
        )
        .await
        .unwrap();
    assert_eq!(preview[0].payload["message"], "Preview only");
    assert_eq!(
        host.service()
            .extension_state(&key, &owner)
            .unwrap()
            .revision,
        0
    );
    let control = &preview[0].payload["presentation"]["actions"][0];
    assert_eq!(control["label"], "Save checkpoint");
    let ticket: FrameId = serde_json::from_value(control["ticket"].clone()).unwrap();
    let choose = || {
        frame(
            &session,
            ClientRequestKind::ActivatePluginAction {
                session: key.clone(),
                ticket: ticket.clone(),
            },
        )
    };
    paused.go.notify_one();
    let result = host
        .handle_controlled(choose(), Some("fixture-owner"), Some(proof))
        .await
        .unwrap();
    assert_eq!(result[0].payload["message"], "private rev 1");
    assert!(result[0].seq.is_none());
    assert!(matches!(
        host.handle_controlled(choose(), Some("fixture-owner"), Some(proof))
            .await,
        Err(HostError::Forbidden)
    ));
    assert_eq!(host.replay_last_seq(&session).await.unwrap(), tip);
}

#[path = "controller_withdrawal.rs"]
mod controller_withdrawal;

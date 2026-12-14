//! Attaching a connection to a session, through the host's public interface.

use super::*;
use crate::runtime::AgentRuntime;
use norte_code_store_memory::{InMemoryDirectory, InMemoryStore, MemoryReplayJournal};
use norte_code_store_sqlite::SqliteStore;
use raep_types::FrameType;

/// A profile with the given id: the default agent carries `norte-code`, so a
/// map of defaults would be one agent under several names.
fn named_profile(id: &str) -> norte_code_config::Agent {
    norte_code_config::Agent {
        id: id.to_owned(),
        ..norte_code_config::Agent::default()
    }
}

/// A `norte_code.command` extension frame carrying one client request.
fn command_frame(
    session_id: &str,
    kind: norte_code_wire::ClientRequestKind,
    timestamp: i64,
) -> Envelope<serde_json::Value> {
    let request = norte_code_wire::ClientRequest {
        request_id: u64::try_from(timestamp).unwrap_or(0),
        kind,
    };
    let mut frame = Envelope::new(
        FrameType::Extension("norte_code.command".to_owned()),
        serde_json::to_value(request).expect("command payload"),
        timestamp,
    );
    frame.session_id = session_id.to_owned();
    frame
}

#[allow(clippy::too_many_lines)]
async fn attach_delivers_replay_between_attached_and_state(
    journal: Arc<dyn norte_code_core::replay::ReplayJournal>,
) {
    let service = Arc::new(
        Service::new(
            norte_code_config::Config::default(),
            Arc::new(norte_code_core::catalog::Catalog::default()),
            None,
            Arc::new(norte_code_agent::VendorModels),
            Arc::new(InMemoryStore::new()),
            Arc::new(norte::InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    let host = NorteCodeRaepHost::new(
        AgentRuntime::new(
            service,
            std::collections::BTreeMap::from([(
                "norte-code".to_owned(),
                named_profile("norte-code"),
            )]),
            "norte-code",
        )
        .expect("runtime"),
        HostConfig::default(),
        journal,
    )
    .expect("host");
    let directory = std::env::temp_dir().join(format!(
        "norte-code-attach-{}",
        raep_types::FrameId::generate()
    ));
    let first = host
        .handle(Envelope::new(
            standard(StandardFrameType::SessionAttach),
            payload(SessionAttach {
                agent_id: "norte-code".to_owned(),
                agent_override: None,
                create_if_missing: Some(true),
                mode: None,
                takeover: None,
                resume_from_seq: None,
                capabilities: None,
                client_info: None,
                options: None,
            }),
            1,
        ))
        .await
        .expect("initial attach");
    let session_id = first[0].session_id.clone();
    let mut detach = Envelope::new(standard(StandardFrameType::SessionDetach), json!({}), 2);
    detach.session_id = session_id.clone();
    host.handle(detach).await.expect("detach");
    host.emit(
        &session_id,
        StandardFrameType::TokenDelta,
        json!({"delta": "replayed"}),
    )
    .await
    .expect("emit replay frame");

    let mut resume = Envelope::new(
        standard(StandardFrameType::SessionAttach),
        payload(SessionAttach {
            agent_id: "norte-code".to_owned(),
            agent_override: None,
            create_if_missing: Some(false),
            mode: None,
            takeover: None,
            resume_from_seq: Some(2),
            capabilities: None,
            client_info: None,
            options: None,
        }),
        3,
    );
    resume.session_id = session_id.clone();
    let resumed = host.handle(resume).await.expect("resume");
    assert_eq!(resumed.len(), 3);
    assert_eq!(
        resumed
            .iter()
            .map(|frame| frame.kind.clone())
            .collect::<Vec<_>>(),
        [
            // The missed frames come first: the attach frame that follows
            // names the window they fill.
            standard(StandardFrameType::TokenDelta),
            standard(StandardFrameType::SessionAttached),
            standard(StandardFrameType::SessionState),
        ]
    );
    let current_seq = resumed
        .iter()
        .filter_map(|frame| frame.seq)
        .max()
        .expect("resumed sequence");
    let mut future_ack = Envelope::new(
        standard(StandardFrameType::Ack),
        json!({"last_seq": current_seq.saturating_add(1)}),
        4,
    );
    future_ack.session_id = session_id.clone();
    assert!(matches!(
        host.handle(future_ack).await,
        Err(HostError::InvalidFrame(message)) if message.contains("exceeds")
    ));
    let mut ack = Envelope::new(
        standard(StandardFrameType::Ack),
        json!({"last_seq": current_seq}),
        5,
    );
    ack.session_id = session_id;
    host.handle(ack).await.expect("ack emitted frames");
    assert_eq!(
        resumed
            .iter()
            .filter_map(|frame| frame.seq)
            .collect::<Vec<_>>(),
        [3, 4, 5]
    );
    let _ = std::fs::remove_dir_all(directory);
}

fn replay_dir() -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "norte-code-replay-{}",
        raep_types::FrameId::generate()
    ))
}

#[tokio::test]
async fn a_file_journal_replays_between_attached_and_state() {
    Box::pin(attach_delivers_replay_between_attached_and_state(Arc::new(
        norte_code_store_jsonl::JsonlReplayJournal::open(replay_dir(), 64 * 1024),
    )))
    .await;
}

#[tokio::test]
async fn a_memory_journal_replays_between_attached_and_state() {
    Box::pin(attach_delivers_replay_between_attached_and_state(Arc::new(
        MemoryReplayJournal::new(64 * 1024),
    )))
    .await;
}

#[tokio::test]
async fn a_sqlite_journal_replays_between_attached_and_state() {
    let store = SqliteStore::in_memory().await.expect("store");
    Box::pin(attach_delivers_replay_between_attached_and_state(Arc::new(
        store.replay(64 * 1024),
    )))
    .await;
}

#[tokio::test]
async fn attaching_emits_schema_shaped_state_without_replaying_history() {
    let service = Arc::new(
        Service::new(
            norte_code_config::Config::default(),
            Arc::new(norte_code_core::catalog::Catalog::default()),
            None,
            Arc::new(norte_code_agent::VendorModels),
            Arc::new(InMemoryStore::new()),
            Arc::new(norte::InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    let host = NorteCodeRaepHost::new(
        AgentRuntime::new(
            service,
            std::collections::BTreeMap::from([(
                "norte-code".to_owned(),
                named_profile("norte-code"),
            )]),
            "norte-code",
        )
        .expect("runtime"),
        HostConfig::default(),
        Arc::new(MemoryReplayJournal::new(64 * 1024)),
    )
    .expect("host");
    let hello = host.hello();
    assert_eq!(hello.payload["limits"]["max_concurrent_jobs"], 8);
    assert_eq!(hello.payload["limits"]["job_output_retention_s"], 86_400);
    let info = host.info();
    assert_eq!(info["limits"]["max_concurrent_jobs"], 8);
    assert_eq!(info["limits"]["job_output_retention_s"], 86_400);
    let frame = Envelope::new(
        standard(StandardFrameType::SessionAttach),
        json!({"agent_id": "norte-code", "create_if_missing": true}),
        1,
    );
    let frames = host.handle(frame).await.expect("attach");
    assert_eq!(frames.len(), 2, "attach must not replay history");
    assert_eq!(frames[0].kind, standard(StandardFrameType::SessionAttached));
    assert_eq!(frames[0].payload["created"], true);
    assert_eq!(frames[0].payload["mode"], "controller");
    assert_eq!(frames[0].payload["last_seq"], 0);
    assert_eq!(frames[1].kind, standard(StandardFrameType::SessionState));
    assert_eq!(frames[1].payload["status"], "ACTIVE");
    assert!(
        frames[1].payload["history_summary"].is_array(),
        "SESSION_STATE must carry history_summary"
    );
}
#[tokio::test]
async fn attaching_existing_session_infers_its_agent_from_service() {
    let service = || {
        Arc::new(
            Service::new(
                norte_code_config::Config::default(),
                Arc::new(norte_code_core::catalog::Catalog::default()),
                None,
                Arc::new(norte_code_agent::VendorModels),
                Arc::new(InMemoryStore::new()),
                Arc::new(norte::InMemoryBlobStore::new()),
                "system",
            )
            .expect("service"),
        )
    };
    let subagent_service = service();
    // One runtime serves every profile, so the session is created under the
    // profile it belongs to, not by a second service instance.
    // The runtime installs them, so the service sees the same map the host does.
    let subagent_service =
        subagent_service.with_agent_profiles(std::collections::BTreeMap::from([
            ("norte-code".to_owned(), named_profile("norte-code")),
            (
                "norte-code-subagent".to_owned(),
                named_profile("norte-code-subagent"),
            ),
        ]));
    let session_id = Arc::clone(&subagent_service)
        .start_session_for("norte-code-subagent".to_owned(), None)
        .await
        .expect("start session")
        .to_string();
    let host = NorteCodeRaepHost::new(
        AgentRuntime::new(
            subagent_service,
            std::collections::BTreeMap::from([
                ("norte-code".to_owned(), named_profile("norte-code")),
                (
                    "norte-code-subagent".to_owned(),
                    named_profile("norte-code-subagent"),
                ),
            ]),
            "norte-code",
        )
        .expect("runtime"),
        HostConfig {
            agent_id: "norte-code".to_owned(),
            ..HostConfig::default()
        },
        Arc::new(MemoryReplayJournal::new(64 * 1024)),
    )
    .expect("host");
    let created = host
        .handle(Envelope::new(
            standard(StandardFrameType::SessionAttach),
            json!({"agent_id":"norte-code-subagent","create_if_missing":true}),
            3,
        ))
        .await
        .expect("create named attachment");
    let created_session = &created.first().expect("attached").session_id;
    assert_eq!(
        host.agent_for_session(created_session),
        "norte-code-subagent"
    );
    let summary = host
        .session_summary(&session_id, "alice")
        .await
        .expect("session summary");
    assert_eq!(
        summary.agent.as_ref().map(|agent| agent.id.as_str()),
        Some("norte-code-subagent")
    );
    let mut frame = Envelope::new(
        standard(StandardFrameType::SessionAttach),
        json!({"agent_id": "norte-code-subagent", "create_if_missing": false}),
        1,
    );
    frame.session_id = session_id;

    assert!(
        host.handle(frame)
            .await
            .expect("attach to existing subagent session")
            .iter()
            .any(|frame| frame.kind == standard(StandardFrameType::SessionAttached))
    );
}
#[tokio::test]
#[allow(clippy::too_many_lines)] // one flow, read top to bottom.
async fn session_summaries_keep_the_confirmed_model_after_reattach() {
    use norte_code_config::Config;
    use norte_code_core::catalog::Catalog;

    use norte_code_wire::catalog::{Models, Providers};

    let providers: Providers = serde_json::from_value(json!({"providers": {
        "test": {"name": "Test", "environment_keys": [], "wires": [
            {"api": "http://127.0.0.1:1/v1", "schema": "openai", "auth": "disabled"}
        ]}
    }}))
    .expect("providers");
    let models: Models = serde_json::from_value(json!({"models": [
        {"id": "initial", "provider_id": "test"},
        {"id": "selected", "provider_id": "test"}
    ]}))
    .expect("models");
    let catalog = Arc::new(Catalog::new(providers, models).expect("catalog"));
    let store = Arc::new(InMemoryStore::new());
    let directory = Arc::new(InMemoryDirectory::new());
    let build = |name: String| {
        let config = Config {
            id: name.clone(),
            name,
            ..Config::default()
        };
        let spec =
            norte_code_agent::ModelSpec::from_catalog(&config, &catalog, "test", "initial", None)
                .expect("spec");
        Service::with_directory(
            config,
            Arc::clone(&catalog),
            Some(spec),
            Arc::new(norte_code_agent::VendorModels),
            store.clone(),
            Arc::new(norte::InMemoryBlobStore::new()),
            directory.clone(),
            "system",
        )
    };
    let owner_name = "alternate";
    let service = Arc::new(build("norte-code".to_owned()).await.expect("service"));
    let mut alternate = named_profile(owner_name);
    alternate.default_provider = Some("test".to_owned());
    alternate.default_model = Some("initial".to_owned());
    let runtime = AgentRuntime::new(
        service.clone(),
        std::collections::BTreeMap::from([
            ("norte-code".to_owned(), named_profile("norte-code")),
            (owner_name.to_owned(), alternate),
        ]),
        "norte-code",
    )
    .expect("runtime");
    let key = service
        .start_session_for(owner_name.to_owned(), None)
        .await
        .expect("session");
    assert_eq!(service.session_model(&key).as_deref(), Some("test/initial"));
    let host = NorteCodeRaepHost::new(
        runtime,
        HostConfig::default(),
        Arc::new(MemoryReplayJournal::new(64 * 1024)),
    )
    .expect("host");
    let attach = |timestamp| {
        let mut frame = Envelope::new(
            standard(StandardFrameType::SessionAttach),
            json!({"agent_id": owner_name, "create_if_missing": false}),
            timestamp,
        );
        frame.session_id = key.to_string();
        frame
    };
    host.handle(attach(1)).await.expect("initial attach");
    host.handle(command_frame(
        key.as_str(),
        norte_code_wire::ClientRequestKind::SetModel {
            session: key.clone(),
            provider: "test".to_owned(),
            model: "selected".to_owned(),
        },
        2,
    ))
    .await
    .expect("switch model");
    assert_eq!(
        service.session_model(&key).as_deref(),
        Some("test/selected")
    );

    let attached = host.handle(attach(3)).await.expect("reattach");
    assert_eq!(attached[0].payload["agent"]["model"]["id"], "selected");
    // The agent of the session is the one that answers, not the host's default.
    assert_eq!(attached[0].payload["agent"]["id"], owner_name);
    let summary = host
        .session_summary(key.as_str(), "alice")
        .await
        .expect("summary");
    assert_eq!(
        summary.model.as_ref().map(|model| model.id.as_str()),
        Some("selected")
    );
    assert_eq!(summary.provider.as_deref(), Some("test"));
    let listed = host.session_summaries("alice").await;
    assert_eq!(listed.len(), 1);
    assert_eq!(
        listed[0].model.as_ref().map(|model| model.id.as_str()),
        Some("selected")
    );
    assert_eq!(listed[0].provider.as_deref(), Some("test"));
}
#[tokio::test]
async fn observer_attach_can_read_history_but_cannot_control_session() {
    let service = Arc::new(
        Service::new(
            norte_code_config::Config::default(),
            Arc::new(norte_code_core::catalog::Catalog::default()),
            None,
            Arc::new(norte_code_agent::VendorModels),
            Arc::new(InMemoryStore::new()),
            Arc::new(norte::InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    let host = NorteCodeRaepHost::new(
        AgentRuntime::new(
            service,
            std::collections::BTreeMap::from([(
                "norte-code".to_owned(),
                named_profile("norte-code"),
            )]),
            "norte-code",
        )
        .expect("runtime"),
        HostConfig::default(),
        Arc::new(MemoryReplayJournal::new(64 * 1024)),
    )
    .expect("host");
    let attached = host
        .handle(Envelope::new(
            standard(StandardFrameType::SessionAttach),
            json!({
                "agent_id": "norte-code",
                "create_if_missing": true,
                "mode": "observer"
            }),
            1,
        ))
        .await
        .expect("observer attach");
    let session_id = attached[0].session_id.clone();
    let mut history = Envelope::new(
        standard(StandardFrameType::HistoryGet),
        json!({"limit": 10}),
        2,
    );
    history.session_id = session_id.clone();
    assert!(host.handle(history).await.is_ok());

    let mut input = Envelope::new(
        standard(StandardFrameType::UserInput),
        json!({"prompt": "must be rejected"}),
        3,
    );
    input.session_id = session_id;
    input.turn_id = Some(raep_types::TurnId::new("turn-1").expect("turn id"));
    let answer = host.handle(input).await;
    assert!(
        matches!(answer, Err(HostError::InvalidFrame(ref message)) if message.contains("observer")),
        "{answer:?}"
    );
}
#[tokio::test]
async fn observer_attach_can_read_a_cost_report_but_not_change_the_session() {
    let service = Arc::new(
        Service::new(
            norte_code_config::Config::default(),
            Arc::new(norte_code_core::catalog::Catalog::default()),
            None,
            Arc::new(norte_code_agent::VendorModels),
            Arc::new(InMemoryStore::new()),
            Arc::new(norte::InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    let host = NorteCodeRaepHost::new(
        AgentRuntime::new(
            service,
            std::collections::BTreeMap::from([(
                "norte-code".to_owned(),
                named_profile("norte-code"),
            )]),
            "norte-code",
        )
        .expect("runtime"),
        HostConfig::default(),
        Arc::new(MemoryReplayJournal::new(64 * 1024)),
    )
    .expect("host");
    let attached = host
        .handle(Envelope::new(
            standard(StandardFrameType::SessionAttach),
            json!({
                "agent_id": "norte-code",
                "create_if_missing": true,
                "mode": "observer"
            }),
            1,
        ))
        .await
        .expect("observer attach");
    let session_id = attached[0].session_id.clone();

    let mut report = command_frame(
        &session_id,
        norte_code_wire::ClientRequestKind::CostReport {
            session: Some(norte_code_wire::SessionKey::new(session_id.clone())),
        },
        2,
    );
    report.session_id = session_id.clone();
    assert!(host.handle(report).await.is_ok());
}

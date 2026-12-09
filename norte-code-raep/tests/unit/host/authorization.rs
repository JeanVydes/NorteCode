//! What a principal is allowed to do, and what a host must never print.

use super::HostConfig;
use crate::runtime::AgentRuntime;
use crate::{HostError, NorteCodeRaepHost};
use norte_code_agent::Service;
use std::sync::Arc;

/// A profile with the given id: the default agent carries `norte-code`, so a
/// map of defaults would be one agent under several names.
fn named_profile(id: &str) -> norte_code_config::Agent {
    norte_code_config::Agent {
        id: id.to_owned(),
        ..norte_code_config::Agent::default()
    }
}

fn host(auth_principals: &[(&str, &str)]) -> NorteCodeRaepHost {
    let service = Arc::new(
        Service::new(
            norte_code_config::Config::default(),
            Arc::new(norte_code_core::catalog::Catalog::default()),
            None,
            Arc::new(norte_code_agent::VendorModels),
            Arc::new(norte_code_store_memory::InMemoryStore::new()),
            Arc::new(norte::InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    NorteCodeRaepHost::new(
        AgentRuntime::new(
            service,
            std::collections::BTreeMap::from([(
                "norte-code".to_owned(),
                named_profile("norte-code"),
            )]),
            "norte-code",
        )
        .expect("runtime"),
        HostConfig {
            auth_principals: auth_principals
                .iter()
                .map(|(token, principal)| ((*token).to_owned(), (*principal).to_owned()))
                .collect(),
            ..HostConfig::default()
        },
        Arc::new(norte_code_store_memory::MemoryReplayJournal::new(64 * 1024)),
    )
    .expect("host")
}

#[test]
fn only_the_admin_principal_administers_an_authenticated_host() {
    let host = host(&[("token-a", "alice"), ("token-admin", "admin")]);
    assert!(host.is_administrator("admin"));
    assert!(!host.is_administrator("alice"));
    assert!(!host.is_administrator("anonymous"));
}

#[test]
fn an_unauthenticated_host_has_one_trust_domain() {
    let host = host(&[]);
    assert!(
        host.is_administrator("anyone"),
        "a local host has no one to distinguish"
    );
}

#[test]
fn a_host_configs_debug_output_never_shows_a_token() {
    let config = HostConfig {
        auth_token: Some("legacy-token".to_owned()),
        auth_principals: [("secret-token-a".to_owned(), "alice".to_owned())]
            .into_iter()
            .collect(),
        ..HostConfig::default()
    };
    let printed = format!("{config:?}");
    assert!(!printed.contains("secret-token-a"), "{printed}");
    assert!(!printed.contains("legacy-token"), "{printed}");
    assert!(printed.contains("redacted"), "{printed}");
}

#[tokio::test]
async fn an_idempotency_key_is_scoped_by_its_principal() {
    let host = host(&[("token-a", "alice"), ("token-b", "bob")]);
    host.remember_create_key("alice", "same-word", "session-a")
        .await;
    assert_eq!(
        host.session_for_create_key("alice", "same-word").await,
        Some("session-a".to_owned())
    );
    assert_eq!(
        host.session_for_create_key("bob", "same-word").await,
        None,
        "bob's key is his own, not alice's session"
    );
}

#[tokio::test]
async fn one_key_is_admitted_once_and_released_after_a_failure() {
    use crate::host::session_keys::CreateAdmission;
    let host = host(&[]);
    let CreateAdmission::Admitted(first) = host.admit_create("alice", "k").await else {
        panic!("first request owns the key")
    };
    let CreateAdmission::InFlight(mut duplicate) = host.admit_create("alice", "k").await else {
        panic!("duplicate waits")
    };
    assert!(matches!(
        host.admit_create("bob", "k").await,
        CreateAdmission::Admitted(_)
    ));
    drop(first);
    assert!(
        duplicate.changed().await.is_err(),
        "a delayed waiter observes completion"
    );
    let CreateAdmission::Admitted(_retry) = host.admit_create("alice", "k").await else {
        panic!("a cancelled owner releases its key")
    };
    host.remember_create_key("alice", "k", "s").await;
    assert!(matches!(
        host.admit_create("alice", "k").await,
        CreateAdmission::Known(session) if session == "s"
    ));
}

#[test]
fn a_takeover_leaves_exactly_one_controller() {
    use crate::host::attachments::{Attachment, AttachmentLifetime, Attachments};
    use raep_types::{AttachMode, ClientCapabilities, FrameId};

    let attachment = |client: &str, mode| Attachment {
        id: FrameId::generate(),
        client_id: Some(client.to_owned()),
        mode,
        capabilities: ClientCapabilities::default(),
        lifetime: AttachmentLifetime::Stream,
    };
    let mut attachments = Attachments::new(attachment("first", AttachMode::Controller));
    // The same client id again must not produce a second controller.
    let opened = attachments.open(attachment("first", AttachMode::Controller));
    assert!(opened.revoked.is_empty() || opened.revoked == ["first"]);
    assert!(attachments.controller().is_some());
    assert_eq!(
        attachments
            .observers()
            .filter(|held| held.mode == AttachMode::Controller)
            .count(),
        0,
        "no observer keeps controller authority"
    );
    let opened = attachments.open(attachment("second", AttachMode::Controller));
    assert_eq!(
        opened.revoked,
        ["first"],
        "the previous controller loses it"
    );
    assert_eq!(
        attachments
            .controller()
            .and_then(|held| held.client_id.as_deref()),
        Some("second")
    );
}

#[tokio::test]
async fn a_refused_attach_leaves_no_controller_behind() {
    let service = Arc::new(
        Service::new(
            norte_code_config::Config::default(),
            Arc::new(norte_code_core::catalog::Catalog::default()),
            None,
            Arc::new(norte_code_agent::VendorModels),
            Arc::new(norte_code_store_memory::InMemoryStore::new()),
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
        Arc::new(norte_code_store_memory::MemoryReplayJournal::new(64 * 1024)),
    )
    .expect("host");
    // The first client controls the session.
    let first = raep_types::Envelope::new(
        raep_types::FrameType::Standard(raep_types::StandardFrameType::SessionAttach),
        serde_json::json!({"agent_id": "norte-code", "create_if_missing": true}),
        1,
    );
    let attached = host.handle(first).await.expect("attach");
    let session = attached[0].session_id.clone();
    // The second asks for control without a takeover: it is refused, and must
    // not become a second controller on the way to being refused.
    let mut second = raep_types::Envelope::new(
        raep_types::FrameType::Standard(raep_types::StandardFrameType::SessionAttach),
        serde_json::json!({"agent_id": "norte-code", "takeover": false}),
        2,
    );
    second.session_id = session.clone();
    second.ext = Some(serde_json::json!({"norte_code": {"client_id": "other-client"}}));
    let refused = host.handle(second).await;
    assert!(
        refused.is_err(),
        "a second controller is refused: {refused:?}"
    );
    // And the session is still controlled by the first only: a command from
    // the unnamed connection is an observer's, not a controller's.
    let state = host.state.lock().await;
    let attachments = state.attachments.get(&session).expect("attachments");
    assert!(attachments.controller().is_some());
}

#[tokio::test]
async fn installing_a_plugin_needs_the_admin_principal() {
    use norte_code_wire::{ClientRequest, ClientRequestKind};
    use raep_types::{Envelope, FrameType};

    let service = Arc::new(
        Service::new(
            norte_code_config::Config::default(),
            Arc::new(norte_code_core::catalog::Catalog::default()),
            None,
            Arc::new(norte_code_agent::VendorModels),
            Arc::new(norte_code_store_memory::InMemoryStore::new()),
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
        HostConfig {
            auth_principals: [
                ("token-a".to_owned(), "alice".to_owned()),
                ("token-admin".to_owned(), "admin".to_owned()),
            ]
            .into_iter()
            .collect(),
            ..HostConfig::default()
        },
        Arc::new(norte_code_store_memory::MemoryReplayJournal::new(64 * 1024)),
    )
    .expect("host");
    let request = ClientRequest {
        request_id: 1,
        kind: ClientRequestKind::RemovePlugin {
            name: "anything".to_owned(),
        },
    };
    let mut frame = Envelope::new(
        FrameType::Extension("norte_code.command".to_owned()),
        serde_json::to_value(request).expect("request"),
        1,
    );
    frame.session_id = "session".to_owned();

    let mut report = frame.clone();
    report.payload = serde_json::to_value(ClientRequest {
        request_id: 2,
        kind: ClientRequestKind::ListTelemetryOverview {
            window: norte_code_wire::overview::TelemetryWindow::default(),
            recent: None,
        },
    })
    .expect("report");
    assert!(matches!(
        host.handle_as(report, Some("alice")).await,
        Err(HostError::Forbidden)
    ));
    let refused = host.handle_as(frame.clone(), Some("alice")).await;
    assert!(matches!(refused, Err(HostError::Forbidden)), "{refused:?}");
    // The admin reaches the operation itself, which fails because the plugin
    // does not exist - not because of authorization.
    let allowed = host.handle_as(frame, Some("admin")).await;
    assert!(!matches!(allowed, Err(HostError::Forbidden)), "{allowed:?}");
}

#[tokio::test]
async fn frames_of_one_session_are_numbered_in_the_order_they_were_emitted() {
    use raep_types::{Envelope, FrameType};

    let service = Arc::new(
        Service::new(
            norte_code_config::Config::default(),
            Arc::new(norte_code_core::catalog::Catalog::default()),
            None,
            Arc::new(norte_code_agent::VendorModels),
            Arc::new(norte_code_store_memory::InMemoryStore::new()),
            Arc::new(norte::InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    let host = Arc::new(
        NorteCodeRaepHost::new(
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
            Arc::new(norte_code_store_memory::MemoryReplayJournal::new(
                1024 * 1024,
            )),
        )
        .expect("host"),
    );
    // Twenty emitters race for one session's sequence.
    let mut tasks = Vec::new();
    for _ in 0..20 {
        let host = Arc::clone(&host);
        tasks.push(tokio::spawn(async move {
            let frame = Envelope::new(
                FrameType::Extension("test".to_owned()),
                serde_json::json!({}),
                0,
            );
            host.emit_frame("session", frame).await.expect("emit")
        }));
    }
    let mut seqs = Vec::new();
    for task in tasks {
        seqs.push(task.await.expect("task").seq.expect("a sequence"));
    }
    seqs.sort_unstable();
    assert_eq!(
        seqs,
        (1..=20).collect::<Vec<_>>(),
        "no number repeats or is skipped"
    );
    // And the journal holds them in that order.
    let window = host.replay_after("session", 0).await.expect("window");
    let stored: Vec<u64> = window
        .frames
        .iter()
        .filter_map(|frame| frame.envelope.seq)
        .collect();
    assert_eq!(stored, (1..=20).collect::<Vec<_>>());
}

#[tokio::test]
async fn one_frame_id_runs_once_even_when_two_copies_arrive_together() {
    use raep_types::{Envelope, FrameType};

    let service = Arc::new(
        Service::new(
            norte_code_config::Config::default(),
            Arc::new(norte_code_core::catalog::Catalog::default()),
            None,
            Arc::new(norte_code_agent::VendorModels),
            Arc::new(norte_code_store_memory::InMemoryStore::new()),
            Arc::new(norte::InMemoryBlobStore::new()),
            "system",
        )
        .expect("service"),
    );
    let host = Arc::new(
        NorteCodeRaepHost::new(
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
            Arc::new(norte_code_store_memory::MemoryReplayJournal::new(
                1024 * 1024,
            )),
        )
        .expect("host"),
    );
    // The same frame, sent twice at once: both must get the same answer and
    // the host must run it once.
    // The same frame, id included: the id is what names the request.
    let mut frame = Envelope::new(
        FrameType::Extension("norte_code.command".to_owned()),
        serde_json::to_value(norte_code_wire::ClientRequest {
            request_id: 1,
            kind: norte_code_wire::ClientRequestKind::CreateSession { title: None },
        })
        .expect("request"),
        0,
    );
    frame.session_id = String::new();
    let (first, second) = tokio::join!(
        host.handle_as(frame.clone(), Some("alice")),
        host.handle_as(frame, Some("alice"))
    );
    let first = first.expect("first");
    let second = second.expect("second");
    assert_eq!(
        serde_json::to_value(&first).expect("first"),
        serde_json::to_value(&second).expect("second"),
        "the duplicate gets the answer of the one run"
    );
}

#[tokio::test]
async fn completed_mutation_with_oversized_reply_is_not_run_again() {
    let host = host(&[]);
    let frame = raep_types::Envelope::new(
        raep_types::FrameType::Extension("norte_code.command".to_owned()),
        serde_json::to_value(norte_code_wire::ClientRequest {
            request_id: 1,
            kind: norte_code_wire::ClientRequestKind::CreateSession {
                title: Some("a".repeat(1024 * 1024)),
            },
        })
        .expect("request"),
        0,
    );
    let response = host
        .handle(frame.clone())
        .await
        .expect("first call succeeds");
    assert!(serde_json::to_vec(&response).expect("encoded").len() > 1024 * 1024);
    assert!(matches!(
        host.handle(frame).await,
        Err(HostError::ResponseNotRetained)
    ));
}

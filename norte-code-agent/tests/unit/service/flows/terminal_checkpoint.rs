//! Exercise the public service turn stream and startup repair against each directory/graph.
use super::*;
use norte_code_core::directory::StoredSession;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::Notify;
mod input;
mod pins;
mod plugin_state;

struct Fault {
    commit_after_wait: bool,
    inner: Arc<dyn SessionDirectory>,
    fail: AtomicBool,
    writing: Notify,
    release: Notify,
}
#[async_trait]
impl SessionDirectory for Fault {
    async fn sessions(&self) -> norte::Result<Vec<StoredSession>> {
        self.inner.sessions().await
    }
    async fn save_session(&self, row: &StoredSession) -> norte::Result<()> {
        let terminal = row
            .stats
            .as_ref()
            .is_some_and(|s| s.pending_terminal_turn.is_none() && !s.turn_boundaries.is_empty());
        if terminal && self.fail.load(Ordering::SeqCst) {
            self.writing.notify_one();
            self.release.notified().await;
            if !self.commit_after_wait {
                return Err(norte::Error::Other("injected terminal save failure".into()));
            }
        }
        self.inner.save_session(row).await
    }
    async fn delete_session(&self, key: &str) -> norte::Result<()> {
        self.inner.delete_session(key).await
    }
    async fn clear_data(&self) -> norte::Result<()> {
        self.inner.clear_data().await
    }
    async fn repair_interrupted(&self) -> norte::Result<usize> {
        self.inner.repair_interrupted().await
    }
}
type Backend = (Arc<dyn crate::runtime::Store>, Arc<dyn DirectoryBackend>);

async fn disk(root: &Path, sqlite: bool) -> Backend {
    if sqlite {
        let store = Arc::new(
            SqliteStore::open(root.join("sessions.db"))
                .await
                .expect("open SQLite"),
        );
        (store.clone(), store)
    } else {
        (
            Arc::new(
                norte_code_store_jsonl::JsonlStore::open(root.join("graph.jsonl"))
                    .expect("open JSONL graph"),
            ),
            Arc::new(
                norte_code_store_jsonl::JsonlDirectory::open(root.join("directory"))
                    .expect("open JSONL directory"),
            ),
        )
    }
}
async fn open(backend: &Backend) -> Service {
    Service::with_directory(
        config(),
        catalog(),
        Some(spec("scripted")),
        Arc::new(ScriptedFactory {
            model: scripted_model(),
        }),
        backend.0.clone(),
        Arc::new(InMemoryBlobStore::new()),
        backend.1.clone(),
        "system",
    )
    .await
    .expect("open service")
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn terminal_checkpoint_failure_is_correlated_and_repaired_on_real_stores() {
    // In-memory has no process persistence: the reopened host shares its live backend;
    // both disk variants instead open fresh directory and graph handles.
    for mode in ["memory", "jsonl", "sqlite"] {
        let root = std::env::temp_dir().join(format!("norte-terminal-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("test root");
        let mut backend: Backend = if mode == "memory" {
            (
                Arc::new(InMemoryStore::new()),
                Arc::new(InMemoryDirectory::new()),
            )
        } else {
            disk(&root, mode == "sqlite").await
        };
        let mut service = open(&backend).await;
        let fault = Arc::new(Fault {
            commit_after_wait: false,
            inner: service.directory.clone(),
            fail: AtomicBool::new(true),
            writing: Notify::new(),
            release: Notify::new(),
        });
        service.directory = fault.clone();
        let service = Arc::new(service);
        let key = service.create_session(None).await.expect("create");
        let stream = service
            .start_turn(
                (
                    7_u64,
                    Some(
                        norte_code_core::session_stats::PublicTurnId::new("alias-after-restart")
                            .expect("public id"),
                    ),
                ),
                Some(key.clone()),
                Some("once".into()),
                vec![],
                None,
                false,
            )
            .await
            .expect("admit");
        tokio::time::timeout(Duration::from_secs(10), fault.writing.notified())
            .await
            .expect("entered terminal write");
        assert!(!service.cancel_turn(&key), "cannot steal another publisher");
        assert!(
            service.turns.publish(&key, 1).is_none(),
            "cannot publish twice"
        );
        fault.release.notify_one();
        let events: Vec<_> = stream.collect().await;
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(&e.kind, ServerEventKind::TurnStopped(s) if s.turn == Some(1)))
                .count(),
            1
        );
        assert!(
            events.iter().any(
                |e| matches!(&e.kind,ServerEventKind::Error(e) if e.code==ErrorCode::Internal)
            )
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(&e.kind, ServerEventKind::TurnFinished(_)))
        );
        let row = fault
            .sessions()
            .await
            .expect("row")
            .into_iter()
            .find(|r| r.key == key.as_str())
            .expect("session row");
        let stats = row.stats.expect("stored stats");
        assert_eq!(stats.pending_terminal_turn, Some(1));
        assert!(
            stats.turn_boundaries.is_empty(),
            "no turn boundaries expected"
        );
        let head = backend.0.load(row.norte).await.expect("graph").head;
        assert!(head.is_some());
        drop(service);
        drop(fault);
        if mode != "memory" {
            drop(backend);
            backend = disk(&root, mode == "sqlite").await;
        }
        let reopened = open(&backend).await;
        let row = reopened
            .directory
            .sessions()
            .await
            .expect("repaired row")
            .into_iter()
            .find(|r| r.key == key.as_str())
            .expect("session");
        let stats = row.stats.expect("stats");
        assert_eq!(stats.pending_terminal_turn, None);
        assert_eq!(stats.turn_boundaries.len(), 1);
        assert_eq!(stats.turn_boundaries[0].turn, 1);
        assert_eq!(stats.turn_boundaries[0].head, head);
        assert_eq!(stats.last_turn, 1);
        let name = "alias-after-restart";
        assert_eq!(reopened.history_turn_number(&key, name), Some(1));
        assert_eq!(reopened.history_turn_number(&key, "turn_1"), None);
        assert_eq!(
            reopened
                .public_turn_id(&key, 1)
                .as_ref()
                .map(norte_code_core::session_stats::PublicTurnId::as_str),
            Some(name)
        );
        let (fork, at) = reopened
            .fork_session(&key, None, Some(name), true, false)
            .await
            .expect("fork exact recovered turn");
        assert_eq!(at.as_deref(), Some(name));
        assert_eq!(reopened.history_turn_number(&fork, name), Some(1));
        assert_eq!(
            reopened
                .rewind_session(&fork, name, true, false, false)
                .await
                .expect("rewind by real alias"),
            [name]
        );
        assert!(
            !reopened
                .recover_pending_terminal(&key)
                .await
                .expect("idempotent")
        );
        drop(reopened);
        drop(backend);
        std::fs::remove_dir_all(root).expect("remove test data");
    }
}

#[tokio::test]
async fn terminal_checkpoint_watchdog_cannot_release_the_actual_runner() {
    let service = service();
    let key = service.create_session(None).await.expect("session");
    let owner = service.turns.admit(&key).await.expect("exclusive runner");
    service
        .begin_terminal_turn(&key, 1, None)
        .await
        .expect("journal");
    owner.start(1);
    let mut events = service.delegation_rx_take().expect("watchdog receiver");
    assert!(service.cancel_active_turn(&key, 1));
    let stopped = tokio::time::timeout(Duration::from_secs(8), events.recv())
        .await
        .expect("watchdog")
        .expect("receipt");
    assert!(
        matches!(stopped.kind, ServerEventKind::TurnStopped(ref stop) if stop.turn==Some(1)&&stop.reason==norte_code_wire::TURN_CANCELLED_REASON)
    );
    assert!(
        service.turns.try_admit(&key).is_err(),
        "old runner still owns semaphore"
    );
    assert!(
        service.turns.publish(&key, 1).is_none(),
        "no duplicate terminal after watchdog"
    );
    let (id, _, _) = service.require_record(&key).expect("session");
    let graph = service.store.load(id).await.expect("graph");
    let late = crate::runtime::Node::message(Message::assistant("last write"), graph.head);
    let head = late.id;
    service
        .store
        .commit(crate::runtime::Commit {
            session_id: id,
            expected_version: Some(graph.version),
            nodes: vec![late],
            head: Some(head),
            phase: crate::runtime::Phase::Idle,
            turn: 1,
            metadata: None,
        })
        .await
        .expect("old runner's tail");
    drop(owner);
    let _next = service.turns.try_admit(&key).expect("admission reopens");
    assert!(
        service
            .recover_pending_terminal(&key)
            .await
            .expect("reconcile")
    );
    let checkpoint = service
        .directory
        .sessions()
        .await
        .expect("rows")
        .into_iter()
        .find(|r| r.key == key.as_str())
        .expect("row")
        .stats
        .expect("stats");
    assert_eq!(checkpoint.turn_boundaries[0].head, Some(head));
    assert_eq!(checkpoint.pending_terminal_turn, None);
}

#[derive(Default)]
struct NoTelemetry(std::sync::atomic::AtomicUsize);
#[async_trait]
impl RequestLedger for NoTelemetry {
    async fn record_cost(&self, _: &norte_code_core::costs::CostRecord) -> norte::Result<()> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Err(norte::Error::Other("injected cost failure".into()))
    }
    async fn record_request(
        &self,
        _: &norte_code_core::request_record::RequestRecord,
    ) -> norte::Result<()> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Err(norte::Error::Other("injected telemetry failure".into()))
    }
    async fn costs(
        &self,
        _: Option<&str>,
    ) -> norte::Result<Vec<norte_code_core::costs::CostRecord>> {
        Ok(vec![])
    }
    async fn requests(
        &self,
        _: Option<&str>,
    ) -> norte::Result<Vec<norte_code_core::request_record::RequestRecord>> {
        Ok(vec![])
    }
    async fn requests_since(
        &self,
        _: Option<&str>,
    ) -> norte::Result<Vec<norte_code_core::request_record::RequestRecord>> {
        Ok(vec![])
    }
    async fn requests_query(
        &self,
        _: &norte_code_wire::request_query::RequestQuery,
    ) -> norte::Result<Vec<norte_code_core::request_record::RequestRecord>> {
        Ok(vec![])
    }
}
#[tokio::test]
async fn terminal_checkpoint_is_not_a_telemetry_receipt() {
    let backend: Backend = (
        Arc::new(InMemoryStore::new()),
        Arc::new(InMemoryDirectory::new()),
    );
    let mut service = open(&backend).await;
    let broken = Arc::new(NoTelemetry::default());
    service.ledger = broken.clone();
    let service = Arc::new(service);
    let key = service.create_session(None).await.expect("session");
    let events = service
        .start_turn(
            2,
            Some(key.clone()),
            Some("hello".into()),
            vec![],
            None,
            false,
        )
        .await
        .expect("turn")
        .collect::<Vec<_>>()
        .await;
    assert!(
        broken.0.load(Ordering::Relaxed) > 0,
        "the ledger was actually attempted"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(&e.kind,ServerEventKind::TurnFinished(done) if done.committed))
    );
    let row = service
        .directory
        .sessions()
        .await
        .expect("rows")
        .into_iter()
        .find(|r| r.key == key.as_str())
        .expect("row")
        .stats
        .expect("stats");
    assert_eq!(row.pending_terminal_turn, None);
    assert_eq!(row.turn_boundaries.len(), 1);
}

#[tokio::test]
async fn failed_permission_write_preserves_the_prior_rule_in_memory_and_storage() {
    let backend: Backend = (
        Arc::new(InMemoryStore::new()),
        Arc::new(InMemoryDirectory::new()),
    );
    let mut service = open(&backend).await;
    let fault = Arc::new(Fault {
        commit_after_wait: false,
        inner: service.directory.clone(),
        fail: AtomicBool::new(false),
        writing: Notify::new(),
        release: Notify::new(),
    });
    service.directory = fault.clone();
    let service = Arc::new(service);
    let key = service.start_session(None).await.unwrap();
    send(&service, &key, "record a boundary").await;
    service
        .set_approval_rule(Some(&key), "read", false, false)
        .await
        .unwrap();
    let session = service.require_record(&key).unwrap().0;
    fault.fail.store(true, Ordering::SeqCst);
    for allow in [true, false] {
        let edit = async {
            if allow {
                service
                    .set_approval_rule(Some(&key), "read", true, false)
                    .await
            } else {
                service
                    .forget_approval_rule(Some(&key), "read", false)
                    .await
            }
        };
        let inspect = async {
            fault.writing.notified().await;
            assert!(
                service.approval_rules.denies(session, "read"),
                "unacknowledged edit is invisible"
            );
            fault.release.notify_one();
        };
        let (edited, ()) = tokio::join!(edit, inspect);
        assert!(edited.is_err());
        assert!(service.approval_rules.denies(session, "read"));
        assert!(
            fault.sessions().await.unwrap()[0]
                .denied_tools
                .contains(&"read".to_owned())
        );
    }
}

#[tokio::test]
async fn historical_unnamed_rows_accept_legacy_cursors_but_modern_numeric_names_are_exact() {
    let service = service();
    let key = service.create_session(None).await.expect("session");
    let stream = service
        .start_turn(
            (
                1_u64,
                Some(
                    norte_code_core::session_stats::PublicTurnId::new("1")
                        .expect("numeric public id"),
                ),
            ),
            Some(key.clone()),
            Some("first".into()),
            vec![],
            None,
            false,
        )
        .await
        .expect("admit");
    let _: Vec<_> = stream.collect().await;
    assert_eq!(service.history_turn_number(&key, "1"), Some(1));
    assert_eq!(service.history_turn_number(&key, "turn_1"), None);
    let (modern, _) = service
        .fork_session(&key, None, Some("1"), true, false)
        .await
        .expect("exact numeric public id is valid");
    assert_eq!(service.history_turn_number(&modern, "1"), Some(1));
    service
        .sessions
        .require_mut(&key, |r| {
            r.durable.turn_boundaries[0].public_id = None;
        })
        .expect("legacy-shaped boundary");
    service
        .persist(&key)
        .await
        .expect("persist legacy-shaped boundary");
    for spelling in ["1", "turn_1"] {
        assert_eq!(service.history_turn_number(&key, spelling), Some(1));
        let (_, at) = service
            .fork_session(&key, None, Some(spelling), true, false)
            .await
            .expect("older v1 fork cursor");
        assert_eq!(at.as_deref(), Some("turn_1"));
    }
    assert_eq!(service.history_turn_number(&key, "01"), None);
}

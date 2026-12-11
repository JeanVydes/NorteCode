use super::*;
use norte_code_core::directory::StoredSession;

struct RejectNewBinding(Arc<dyn SessionDirectory>);

#[async_trait]
impl SessionDirectory for RejectNewBinding {
    async fn sessions(&self) -> norte::Result<Vec<StoredSession>> {
        self.0.sessions().await
    }
    async fn save_session(&self, session: &StoredSession) -> norte::Result<()> {
        if session.compacted_from.is_some() {
            return Err(norte::Error::Other(
                "test directory did not commit compaction binding".into(),
            ));
        }
        self.0.save_session(session).await
    }
    async fn delete_session(&self, key: &str) -> norte::Result<()> {
        self.0.delete_session(key).await
    }
    async fn clear_data(&self) -> norte::Result<()> {
        self.0.clear_data().await
    }
    async fn repair_interrupted(&self) -> norte::Result<usize> {
        self.0.repair_interrupted().await
    }
}

#[tokio::test]
async fn sealed_transcript_refused_binding_leaves_original_ids_and_disk_binding_unchanged() {
    let root = std::env::temp_dir().join(format!("norte-seal-failure-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).expect("fixture");
    let (mut service, graph) = backend_with_model("sqlite", &root, model()).await;
    let session = Arc::get_mut(&mut service).expect("isolated service");
    session.directory = Arc::new(RejectNewBinding(session.directory.clone()));
    let key = imported(
        &service,
        &["first message".into(), "last original".into()],
        1,
    )
    .await;
    let original = service.require_record(&key).expect("original").0;
    let expected = public_items(&service, &key).await;
    let report = drain(
        &service,
        ClientRequestKind::Compact {
            session: key.clone(),
        },
    )
    .await;
    assert!(report.iter().any(|event|matches!(&event.kind,ServerEventKind::CompactionFinished(v) if !v.compacted && v.error.as_deref().is_some_and(|e|e.contains("did not commit compaction binding")))), "{report:?}");
    assert_eq!(service.require_record(&key).expect("unchanged").0, original);
    assert_eq!(public_items(&service, &key).await, expected);
    service.shutdown().await.expect("stop");
    drop((service, graph));
    let (reopened, _) = backend("sqlite", &root).await;
    assert_eq!(
        reopened
            .require_record(&key)
            .expect("original after restart")
            .0,
        original
    );
    assert_eq!(public_items(&reopened, &key).await, expected);
    drop(reopened);
    std::fs::remove_dir_all(root).expect("remove temporary fixture");
}

#[tokio::test]
async fn sealed_transcript_checks_retired_head_and_does_not_export_private_bookkeeping() {
    let (service, graph) = backend_with_model("memory", Path::new("."), model()).await;
    let key = imported(&service, &["owned original".into()], 1).await;
    let (old, spec, _) = service.require_record(&key).expect("bound");
    let engine = service
        .engine(&spec.expect("spec"), Some(&key))
        .expect("engine");
    compact(&service, &key).await;
    let current = service.require_record(&key).expect("switched").0;
    let mut export = engine.export(current).await.expect("portable context");
    assert!(
        !serde_json::to_string(&export)
            .expect("serialize")
            .contains("norte_code.compaction_boundary.v1")
    );
    export.session = norte::SessionId::new();
    let restored = engine.import(export).await.expect("portable conversation");
    for id in graph
        .ancestors(restored.head.expect("copied seed"))
        .await
        .expect("nodes")
    {
        assert!(
            SeedAnchor::read(&graph.node(id).await.expect("imported node"))
                .expect("node data")
                .is_none()
        );
    }
    // An inconsistent fixture must not read an independently owned head as this session's history.
    let other = imported(&service, &["another session".into()], 1).await;
    let other_graph = service.require_record(&other).expect("independent").0;
    let fresh = engine.create().await.expect("private fixture");
    engine
        .append_seed(
            fresh.id,
            vec![Message::user("seed")],
            Some(SeedAnchor {
                owner: key.clone(),
                destination: fresh.id,
                open_turn: None,
                previous: Segment {
                    graph: old,
                    head: graph.load(other_graph).await.expect("fixture").head,
                    compacted_from: None,
                    seeded: 0,
                },
            }),
        )
        .await
        .expect("inconsistent test fixture");
    service
        .sessions
        .replace_conversation(&key, current, fresh.id, |r| {
            r.durable.compacted_from = Some(old);
            r.durable.compaction_baseline = 1;
        })
        .expect("test binding");
    let error = service
        .transcript_window(&key, request(1, None))
        .await
        .expect_err("cannot follow inconsistent head");
    assert!(error.to_string().contains("inconsistent sealed head"));
    assert_eq!(public_items(&service, &other).await[0].2, "another session");
}

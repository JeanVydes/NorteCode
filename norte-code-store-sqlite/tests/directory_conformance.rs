//! Conformance of directory, ledger and effect ports across all three adapters.

/// Session identity, crash recovery, idempotent accounting and scoped deletion
/// must give the same answer through every directory implementation.
#[tokio::test]
async fn directory_backends_agree_on_recovery_accounting_and_delete_scope() {
    use norte_code_core::costs::CostRecord;
    use norte_code_core::directory::{DirectoryBackend, StoredSession};
    use norte_code_core::session_stats::StoredStats;
    use norte_code_wire::Phase;

    let root = std::env::temp_dir().join(format!("norte-directory-{}", norte::SessionId::new()));
    let stores: Vec<Box<dyn DirectoryBackend>> = vec![
        Box::new(norte_code_store_memory::InMemoryDirectory::new()),
        Box::new(norte_code_store_jsonl::JsonlDirectory::open(&root).unwrap()),
        Box::new(
            norte_code_store_sqlite::SqliteStore::in_memory()
                .await
                .unwrap(),
        ),
    ];
    for store in stores {
        let row = StoredSession {
            key: "a".into(),
            norte: norte::SessionId::new(),
            title: None,
            title_source: norte_code_wire::SessionTitleSource::User,
            provider: "test".into(),
            model: "model".into(),
            created_at: chrono::Utc::now(),
            phase: Phase::Running,
            stats: Some(StoredStats {
                requests: 9,
                ..Default::default()
            }),
            denied_tools: Vec::new(),
            allowed_tools: Vec::new(),
            compacted_from: None,
            workdir: None,
        };
        let other = StoredSession {
            key: "b".into(),
            norte: norte::SessionId::new(),
            phase: Phase::Idle,
            ..row.clone()
        };
        store.save_session(&row).await.unwrap();
        store.save_session(&other).await.unwrap();
        let started = norte::CallId::new();
        store
            .effect_started(row.norte, started, "tool", "epoch")
            .await
            .unwrap();
        store
            .effect_started(other.norte, started, "tool", "epoch")
            .await
            .unwrap();
        let mut request = CostRecord {
            session: row.key.clone(),
            turn: 1,
            index: 1,
            model: row.model.clone(),
            input_tokens: None,
            output_tokens: None,
            reasoning_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            cost_usd: None,
            recorded_at: row.created_at,
        };
        store.record_cost(&request).await.unwrap();
        request.cost_usd = Some(0.0);
        store.record_cost(&request).await.unwrap();
        assert_eq!(store.costs(Some(&row.key)).await.unwrap(), vec![request]);
        assert_eq!(store.repair_interrupted().await.unwrap(), 1);
        assert_eq!(store.repair_interrupted().await.unwrap(), 0);
        let first = store
            .sessions()
            .await
            .unwrap()
            .into_iter()
            .find(|s| s.key == row.key)
            .unwrap();
        assert_eq!(first.stats, row.stats);
        assert_eq!(first.phase, Phase::Idle);
        store.delete_session(&row.key).await.unwrap();
        store.delete_session(&row.key).await.unwrap();
        assert_eq!(store.costs(None).await.unwrap(), Vec::<CostRecord>::new());
        assert_eq!(store.sessions().await.unwrap(), vec![other.clone()]);
        let intents = store.unfinished_effects().await.unwrap();
        assert_eq!(intents.len(), 1);
        assert_eq!(intents[0].session, other.norte);
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn upload_batches_reject_missing_or_expired_records_without_partial_marks() {
    use norte_code_core::uploads::{MemoryUploadIndex, UploadIndex, UploadRecord};
    use std::sync::Arc;
    let root = std::env::temp_dir().join(format!(
        "norte-upload-conformance-{}",
        norte::SessionId::new()
    ));
    let db = norte_code_store_sqlite::SqliteStore::in_memory()
        .await
        .unwrap();
    let blobs = Arc::new(norte_code_store_jsonl::JsonlBlobStore::open(root.join("blobs")).unwrap());
    let stores: Vec<Box<dyn UploadIndex>> = vec![
        Box::new(MemoryUploadIndex::default()),
        Box::new(
            norte_code_store_jsonl::JsonlUploadIndex::open(root.join("uploads"), blobs).unwrap(),
        ),
        Box::new(db.uploads()),
    ];
    for store in stores {
        let record = UploadRecord {
            id: "one".into(),
            session_id: "s".into(),
            owner: None,
            blob_id: "blob".into(),
            mime_type: "text/plain".into(),
            bytes: 2,
            sha256: "00".into(),
            expires_at: i64::MAX,
            referenced: false,
            details: None,
        };
        store.insert(record.clone()).await.unwrap();
        store
            .insert(UploadRecord {
                id: "expired".into(),
                expires_at: 0,
                ..record
            })
            .await
            .unwrap();
        for id in ["absent", "expired"] {
            assert!(
                store
                    .mark_referenced("s", None, &["one".into(), id.into()])
                    .await
                    .is_err()
            );
            assert!(!store.get("one").await.unwrap().unwrap().referenced);
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

fn stored_session() -> norte_code_core::directory::StoredSession {
    norte_code_core::directory::StoredSession {
        key: "s".into(),
        norte: norte::SessionId::new(),
        title: None,
        title_source: norte_code_wire::SessionTitleSource::User,
        provider: "p".into(),
        model: "m".into(),
        created_at: chrono::Utc::now(),
        phase: norte_code_wire::Phase::Idle,
        stats: None,
        denied_tools: vec![],
        allowed_tools: vec![],
        compacted_from: None,
        workdir: None,
    }
}

#[tokio::test]
async fn competing_claims_have_one_stable_owner_in_every_backend() {
    use norte_code_core::{
        directory::{SessionDirectory, StoredSession},
        uploads::{MemoryUploadIndex, UploadError, UploadIndex},
    };
    use std::sync::Arc;

    let root = std::env::temp_dir().join(format!("norte-claim-{}", norte::SessionId::new()));
    let db = norte_code_store_sqlite::SqliteStore::in_memory()
        .await
        .unwrap();
    let session = stored_session();
    db.save_session(&session).await.unwrap();
    db.save_session(&StoredSession {
        key: "s-2".into(),
        norte: norte::SessionId::new(),
        ..session
    })
    .await
    .unwrap();
    let blob = Arc::new(norte_code_store_jsonl::JsonlBlobStore::open(root.join("blobs")).unwrap());
    let jsonl = || {
        norte_code_store_jsonl::JsonlUploadIndex::open(root.join("uploads"), blob.clone()).unwrap()
    };
    let memory: Arc<dyn UploadIndex> = Arc::new(MemoryUploadIndex::default());
    let pairs: Vec<(Arc<dyn UploadIndex>, Arc<dyn UploadIndex>)> = vec![
        (memory.clone(), memory),
        (Arc::new(jsonl()), Arc::new(jsonl())),
        (Arc::new(db.uploads()), Arc::new(db.uploads())),
    ];
    for (one, two) in pairs {
        assert_eq!(one.session_owner("s").await.unwrap(), None);
        two.claim_session("s-2", "other").await.unwrap();
        let (a, b) = tokio::join!(one.claim_session("s", "a"), two.claim_session("s", "b"));
        let winner = match (a, b) {
            (Ok(()), Err(UploadError::ClaimRejected)) => "a",
            (Err(UploadError::ClaimRejected), Ok(())) => "b",
            other => panic!("unexpected claim outcomes: {other:?}"),
        };
        for index in [one, two] {
            for (key, expected) in [("s", Some(winner)), ("s-2", Some("other")), ("S", None)] {
                assert_eq!(index.session_owner(key).await.unwrap().as_deref(), expected);
            }
            index.claim_session("s", winner).await.unwrap();
            assert_eq!(
                index
                    .session_owners()
                    .await
                    .unwrap()
                    .get("s")
                    .map(String::as_str),
                Some(winner)
            );
        }
    }
    assert!(jsonl().session_owners().await.unwrap().contains_key("s"));
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn session_input_receipts_survive_a_directory_reopen_without_redispatch() {
    use norte_code_core::{
        directory::SessionDirectory,
        session_stats::{StoredStats, input_receipts::InputAdmission},
    };
    use norte_code_store_jsonl::JsonlDirectory;
    use norte_code_store_memory::InMemoryDirectory;
    use norte_code_store_sqlite::SqliteStore;
    use std::num::NonZeroU64;

    let root = std::env::temp_dir().join(format!("norte-input-{}", norte::SessionId::new()));
    let path = root.join("sessions.db");
    let memory = InMemoryDirectory::new();
    let mut session = stored_session();
    let stats = session.stats.insert(StoredStats::default());
    let rows = &mut stats.input_receipts;
    let InputAdmission::Reserved(token) = rows.reserve("owner", "a", [1; 32]).unwrap() else {
        panic!("first admission")
    };
    let execution = rows.accept(token, NonZeroU64::MIN).unwrap();
    stats.pending_terminal_turn = Some(1);
    assert!(matches!(
        rows.reserve("owner", "b", [2; 32]),
        Ok(InputAdmission::Reserved(_))
    ));
    memory.save_session(&session).await.unwrap();
    {
        let jsonl = JsonlDirectory::open(&root).unwrap();
        let sqlite = SqliteStore::open(&path).await.unwrap();
        jsonl.save_session(&session).await.unwrap();
        sqlite.save_session(&session).await.unwrap();
    }
    {
        let jsonl = JsonlDirectory::open(&root).unwrap();
        let sqlite = SqliteStore::open(&path).await.unwrap();
        let stores: [&dyn SessionDirectory; 3] = [&memory, &jsonl, &sqlite];
        for store in stores {
            let mut saved = store.sessions().await.unwrap();
            assert_eq!(saved.len(), 1);
            let mut row = saved.pop().unwrap();
            assert_eq!(row, session);
            let receipts = &mut row.stats.as_mut().unwrap().input_receipts;
            assert!(matches!(
                receipts.reserve("owner", "a", [1; 32]),
                Ok(InputAdmission::Accepted { execution: id, turn }) if id == execution && turn.get() == 1
            ));
            assert!(matches!(
                receipts.reserve("owner", "b", [2; 32]),
                Ok(InputAdmission::OutcomeUnknown)
            ));
        }
    }
    let _ = std::fs::remove_dir_all(root);
}

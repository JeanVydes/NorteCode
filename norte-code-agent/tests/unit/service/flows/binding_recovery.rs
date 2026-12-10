//! A missing binding is not a default agent, and a fork is not a new grant.
use super::*;
use norte::BlobStore;
use norte_code_core::directory::StoredSession;

async fn open(root: &Path, sqlite: bool) -> Arc<Service> {
    let (store, blobs, dir): (
        Arc<dyn crate::runtime::Store>,
        Arc<dyn BlobStore>,
        Arc<dyn DirectoryBackend>,
    ) = if sqlite {
        let db = Arc::new(
            SqliteStore::open(root.join("sessions.db"))
                .await
                .expect("SQLite"),
        );
        (db.clone(), db.clone(), db)
    } else {
        (
            Arc::new(
                norte_code_store_jsonl::JsonlStore::open(root.join("graph.jsonl")).expect("graph"),
            ),
            Arc::new(
                norte_code_store_jsonl::JsonlBlobStore::open(root.join("blobs.jsonl"))
                    .expect("blobs"),
            ),
            Arc::new(
                norte_code_store_jsonl::JsonlDirectory::open(root.join("directory"))
                    .expect("directory"),
            ),
        )
    };
    Arc::new(
        Service::with_directory(
            config(),
            catalog(),
            Some(spec("scripted")),
            Arc::new(ScriptedFactory {
                model: scripted_model(),
            }),
            store,
            blobs,
            dir,
            "system",
        )
        .await
        .expect("host"),
    )
}

async fn row(service: &Service, key: &SessionKey) -> StoredSession {
    service
        .directory
        .sessions()
        .await
        .expect("rows")
        .into_iter()
        .find(|e| e.key == key.as_str())
        .expect("stored row")
}

#[tokio::test]
async fn corrupt_bindings_isolate_one_session_and_fork_denials_survive_restart() {
    for sqlite in [true, false] {
        let root = std::env::temp_dir().join(format!("norte-binding-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).expect("root");
        let service = open(&root, sqlite).await;
        let parent = service.start_session(None).await.expect("parent");
        let damaged = service.start_session(None).await.expect("damaged");
        drain(&service, send_message(Some(parent.clone()), "hello")).await;
        service
            .set_approval_rule(Some(&parent), "read", false, false)
            .await
            .expect("deny");
        service
            .set_approval_rule(Some(&parent), "grep", true, false)
            .await
            .expect("permit");
        let (fork, _) = service
            .fork_session(&parent, None, None, true, false)
            .await
            .expect("fork");
        let fork_id = service.require_record(&fork).expect("open fork").0;
        assert!(service.approval_rules.denies(fork_id, "read"));
        let fork_row = row(&service, &fork).await;
        assert_eq!(
            fork_row.denied_tools,
            row(&service, &parent).await.denied_tools
        );
        assert!(!fork_row.denied_tools.is_empty(), "denied tools expected");
        assert!(
            fork_row.allowed_tools.is_empty(),
            "no tools allowed on the fork"
        );
        let mut healthy_row = row(&service, &parent).await;
        healthy_row.phase = norte_code_wire::Phase::Running;
        service
            .directory
            .save_session(&healthy_row)
            .await
            .expect("stale healthy phase");
        let mut damaged_row = row(&service, &damaged).await;
        // Cover a missing referenced object on one backend and a well-addressed
        // but unsupported binding version on the other. No original files are used.
        let bad = if sqlite {
            norte::BlobId::of(b"missing fixture")
        } else {
            service
                .blobs
                .put(br#"{"version":"future"}"#)
                .await
                .expect("fixture blob")
        };
        damaged_row.phase = norte_code_wire::Phase::Running;
        damaged_row.stats.as_mut().expect("stats").agent_binding = Some(bad);
        service
            .directory
            .save_session(&damaged_row)
            .await
            .expect("fixture row");
        drop(service);
        let resumed = open(&root, sqlite).await;
        assert_eq!(row(&resumed, &damaged).await, damaged_row);
        assert_eq!(
            row(&resumed, &parent).await.phase,
            norte_code_wire::Phase::Idle
        );
        assert!(resumed.require_record(&damaged).is_err());
        let err = resumed.resolve_key(&damaged).expect_err("unavailable");
        assert!(err.to_string().contains("stored agent binding"));
        assert!(resumed.stored_agent_profile(&damaged).is_none());
        assert!(
            resumed
                .session_key_for_engine_id(damaged_row.norte)
                .is_none()
        );
        assert_eq!(resumed.resolve_key(&parent).expect("healthy"), parent);
        assert!(resumed.approval_rules.denies(
            resumed.require_record(&fork).expect("restored fork").0,
            "read"
        ));
        assert!(
            row(&resumed, &fork).await.allowed_tools.is_empty(),
            "no tools allowed after resume"
        );
        drop(resumed);
        std::fs::remove_dir_all(&root).expect("remove test fixture");
    }
}

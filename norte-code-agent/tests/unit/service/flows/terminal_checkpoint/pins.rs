//! Pin writes share the session writer, not a turn admission or a plugin grant.
use super::*;

#[tokio::test]
async fn pin_publication_is_durable_idempotent_and_independent_of_a_busy_turn() {
    for mode in ["memory", "jsonl", "sqlite"] {
        for commit in [false, true] {
            let root = std::env::temp_dir().join(format!("norte-pins-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&root).unwrap();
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
                inner: service.directory.clone(),
                fail: AtomicBool::new(false),
                commit_after_wait: commit,
                writing: Notify::new(),
                release: Notify::new(),
            });
            service.directory = fault.clone();
            let service = Arc::new(service);
            let key = service.start_session(Some("pins".into())).await.unwrap();
            send(&service, &key, "establish a durable turn").await;
            let busy = service.turns.try_admit(&key).unwrap();
            let before = service.pin_epoch(&key).unwrap();
            fault.fail.store(true, Ordering::SeqCst);
            let task = tokio::spawn({
                let (s, k) = (service.clone(), key.clone());
                async move { s.pin_turns(&k, &["turn_1".into()], true).await }
            });
            tokio::time::timeout(Duration::from_secs(5), fault.writing.notified())
                .await
                .unwrap();
            assert_eq!(service.pin_epoch(&key), Some(before));
            assert_eq!(service.pinned_turns(&key), Vec::<String>::new());
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            fault.release.notify_one();
            drop(service.sessions.writer(&key).await.unwrap());
            fault.fail.store(false, Ordering::SeqCst);
            let after = service.pin_epoch(&key).unwrap();
            assert_eq!(after != before, commit);
            let expected: Vec<String> = if commit {
                vec!["turn_1".into()]
            } else {
                vec![]
            };
            assert_eq!(service.pinned_turns(&key), expected);
            let same = service
                .pin_turns(&key, &["turn_1".into()], commit)
                .await
                .unwrap();
            assert_eq!(same, expected);
            assert_eq!(service.pin_epoch(&key), Some(after));
            drop(busy);
            drop(service);
            drop(fault);
            if mode != "memory" {
                drop(backend);
                backend = disk(&root, mode == "sqlite").await;
            }
            let reopened = open(&backend).await;
            assert_eq!(reopened.pinned_turns(&key), expected);
        }
    }
}

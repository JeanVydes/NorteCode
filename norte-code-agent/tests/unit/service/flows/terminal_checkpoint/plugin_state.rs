//! The client can go away while the admitted directory save is pending.
use super::*;
use norte_code_plugin_api::{ExtensionError, StateSnapshot, StateValue};
use norte_code_wire::PluginId;

#[tokio::test]
async fn extension_state_after_disconnect_is_committed_once_or_not_at_all() {
    for succeed in [false, true] {
        let backend: Backend = (
            Arc::new(InMemoryStore::new()),
            Arc::new(InMemoryDirectory::new()),
        );
        let mut service = open(&backend).await;
        let fault = Arc::new(Fault {
            inner: service.directory.clone(),
            fail: AtomicBool::new(false),
            commit_after_wait: succeed,
            writing: Notify::new(),
            release: Notify::new(),
        });
        service.directory = fault.clone();
        let service = Arc::new(service);
        let key = service.start_session(Some("named".into())).await.unwrap();
        send(&service, &key, "establish a durable turn").await;
        let owner = PluginId::new("bookmark");
        let original = service.extension_state(&key, &owner).unwrap();
        fault.fail.store(true, Ordering::SeqCst);
        let task = tokio::spawn({
            let (service, key, owner) = (service.clone(), key.clone(), owner.clone());
            async move {
                service
                    .compare_extension_state(
                        &key,
                        &owner,
                        0,
                        StateValue::new(1, b"value".to_vec()).unwrap(),
                        || Ok(()),
                    )
                    .await
            }
        });
        fault.writing.notified().await;
        assert_eq!(service.extension_state(&key, &owner), Ok(original.clone()));
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        fault.release.notify_one();
        let _finished = service.sessions.writer(&key).await.unwrap();
        let expected = if succeed {
            StateSnapshot {
                revision: 1,
                value: Some(StateValue::new(1, b"value".to_vec()).unwrap()),
            }
        } else {
            original
        };
        assert_eq!(service.extension_state(&key, &owner), Ok(expected.clone()));
        let row = fault
            .sessions()
            .await
            .unwrap()
            .into_iter()
            .find(|row| row.key == key.as_str())
            .unwrap();
        assert_eq!(row.stats.unwrap().extension_state.read(&owner), expected);
        assert_ne!(
            service.extension_state(&key, &owner),
            Err(ExtensionError::Unavailable)
        );
    }
}

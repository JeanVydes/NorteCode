//! A plugin namespace belongs to the logical session, not to an engine graph or an attachment.
use super::transcript_window::backend_with_model;
use super::*;
use norte_code_plugin_api::ExtensionError;
use norte_code_wire::{
    PluginId,
    plugin_state::{MAX_PLUGIN_STATE_BYTES, StateSnapshot, StateValue},
};

fn value(data: &[u8]) -> StateValue {
    StateValue::new(7, data.to_vec()).expect("within fixture limit")
}

async fn cas(
    service: &Arc<Service>,
    key: &SessionKey,
    plugin: &PluginId,
    revision: u64,
    text: &[u8],
) -> Result<StateSnapshot, ExtensionError> {
    service
        .compare_extension_state(key, plugin, revision, value(text), || Ok(()))
        .await
}

#[tokio::test]
async fn extension_state_namespaces_have_one_winner_and_follow_logical_session_storage() {
    for name in ["memory", "jsonl", "sqlite"] {
        let temp = std::env::temp_dir().join(format!("norte-plugin-cas-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&temp).expect("fixture");
        let model: Arc<dyn Model> = Arc::new(
            ScriptedModel::new("test/scripted".parse().unwrap())
                .turn_text("reply")
                .turn_text("summary"),
        );
        let (service, graph) = backend_with_model(name, &temp, model).await;
        let root = service.start_session(Some("named".into())).await.unwrap();
        let a = PluginId::new("a");
        let b = PluginId::new("b");
        assert_eq!(
            service.extension_state(&root, &a),
            Ok(StateSnapshot::default())
        );
        let (one, two) = tokio::join!(
            cas(&service, &root, &a, 0, b"first"),
            cas(&service, &root, &a, 0, b"second")
        );
        let (winner, rejected) = if one.is_ok() { (one, two) } else { (two, one) };
        let winner = winner.expect("one writer wins");
        assert_eq!(rejected, Err(ExtensionError::Conflict { current: 1 }));
        assert_eq!(
            service.extension_state(&root, &b),
            Ok(StateSnapshot::default())
        );
        assert_eq!(
            service
                .compare_extension_state(&root, &a, 1, value(b"not authorized"), || Err::<(), _>(
                    ExtensionError::Revoked
                ))
                .await,
            Err(ExtensionError::Revoked)
        );
        send(&service, &root, "plain message").await;
        let (fork, _) = service
            .fork_session(&root, None, None, true, false)
            .await
            .expect("fork");
        assert_eq!(
            service.extension_state(&fork, &a),
            Ok(StateSnapshot::default())
        );
        let before = service.require_record(&root).unwrap().0;
        let events = drain(
            &service,
            ClientRequestKind::Compact {
                session: root.clone(),
            },
        )
        .await;
        assert!(
            events
                .iter()
                .any(|e| matches!(&e.kind, ServerEventKind::CompactionFinished(c) if c.compacted))
        );
        assert_ne!(service.require_record(&root).unwrap().0, before);
        assert_eq!(service.extension_state(&root, &a), Ok(winner.clone()));
        service.shutdown().await.unwrap();
        drop((service, graph));
        let (reopen, _) = backend_with_model(name, &temp, scripted_model()).await;
        if name == "memory" {
            assert_eq!(
                reopen.extension_state(&root, &a),
                Err(ExtensionError::Unavailable)
            );
        } else {
            assert_eq!(reopen.extension_state(&root, &a), Ok(winner));
            reopen.delete_session_tree(&root).await.unwrap();
            assert_eq!(
                reopen.extension_state(&root, &a),
                Err(ExtensionError::Unavailable)
            );
        }
        drop(reopen);
        std::fs::remove_dir_all(temp).expect("temporary fixture");
    }
}

#[tokio::test]
async fn extension_state_caps_total_bytes_without_evicting_a_neighbor() {
    let host = service();
    let key = host.start_session(None).await.unwrap();
    let chunk = vec![4; MAX_PLUGIN_STATE_BYTES];
    for owner in ["a", "b", "c", "d"] {
        cas(&host, &key, &PluginId::new(owner), 0, &chunk)
            .await
            .unwrap();
    }
    assert_eq!(
        cas(&host, &key, &PluginId::new("overflow"), 0, b"x").await,
        Err(ExtensionError::TooLarge)
    );
    assert_eq!(
        cas(&host, &key, &PluginId::new("a"), 1, b"smaller")
            .await
            .unwrap()
            .revision,
        2
    );
    assert_eq!(
        cas(&host, &key, &PluginId::new("overflow"), 0, b"x")
            .await
            .unwrap()
            .revision,
        1
    );
    assert_eq!(
        host.extension_state(&key, &PluginId::new("b"))
            .unwrap()
            .value
            .unwrap()
            .bytes(),
        &chunk
    );
}

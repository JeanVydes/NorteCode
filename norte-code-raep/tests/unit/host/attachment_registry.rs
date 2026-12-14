use super::*;
use crate::host::attachments::AttachmentLifetime;

fn lease(client: &str, mode: AttachMode) -> Attachment {
    Attachment {
        id: FrameId::generate(),
        client_id: Some(client.to_owned()),
        mode,
        capabilities: ClientCapabilities::default(),
        lifetime: AttachmentLifetime::Standalone,
    }
}

#[test]
fn detaching_an_observer_preserves_the_controller_and_other_clients() {
    let registry = Arc::new(AttachmentRegistry::default());
    let attach = |client, mode| {
        let a = lease(client, mode);
        registry
            .reserve("shared", &a, None)
            .unwrap()
            .grant(a)
            .unwrap()
    };
    attach("alice", AttachMode::Observer);
    assert_eq!(registry.controls("shared", Some("alice")), Some(false));
    attach("bob", AttachMode::Controller);
    attach("carol", AttachMode::Observer);
    let abandoned = lease("never-granted", AttachMode::Controller);
    let pending = registry.reserve("shared", &abandoned, None).unwrap();
    assert_eq!(
        registry.controls("shared", Some("never-granted")),
        Some(false)
    );
    drop(pending);
    registry.detach("shared", Some("alice"));
    assert_eq!(registry.controls("shared", Some("bob")), Some(true));
    assert_eq!(registry.controls("shared", None), Some(false));
    registry.detach("shared", Some("bob"));
    assert!(registry.contains("shared"));
    registry.detach("shared", Some("carol"));
    assert!(!registry.contains("shared"));
}

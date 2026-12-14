//! A pending attach is not a revoked proof; a replaced/closed review channel is.
use super::*;
use crate::host::attachments::{Attachment, AttachmentLifetime};
use futures_util::FutureExt;
use raep_types::{AttachMode, ClientCapabilities};

#[tokio::test]
async fn controller_withdrawal_tracks_the_exact_authenticated_incarnation() {
    let host = host_with_fixture(Arc::new(Paused::default()));
    let session = attach_session(&host).await;
    let (first, proof) = review(&host, &session).await;
    assert!(
        host.leases
            .controller_withdrawn(&session, "other-owner", proof)
            .is_none()
    );
    assert!(
        host.leases
            .controller_withdrawn(&session, "fixture-owner", uuid::Uuid::new_v4())
            .is_none()
    );
    let mut old = Box::pin(
        host.leases
            .controller_withdrawn(&session, "fixture-owner", proof)
            .unwrap(),
    );
    let abandoned = Attachment {
        id: FrameId::generate(),
        client_id: Some("new-client".into()),
        mode: AttachMode::Controller,
        capabilities: ClientCapabilities::default(),
        lifetime: AttachmentLifetime::Stream,
    };
    let pending = host
        .leases
        .reserve(&session, &abandoned, Some(true))
        .unwrap();
    assert!((&mut old).now_or_never().is_none());
    drop(pending);
    assert!((&mut old).now_or_never().is_none());
    let observer = Attachment {
        id: FrameId::generate(),
        client_id: Some("observer".into()),
        mode: AttachMode::Observer,
        ..abandoned
    };
    let observer_id = observer.id.clone();
    host.leases
        .reserve(&session, &observer, None)
        .unwrap()
        .grant(observer)
        .unwrap();
    host.detach_stream(&session, &observer_id);
    assert!((&mut old).now_or_never().is_none());
    let (second, second_proof) = review(&host, &session).await;
    assert!(old.now_or_never().is_some());
    assert!(
        host.leases
            .controller_withdrawn(&session, "fixture-owner", proof)
            .is_none()
    );
    let mut new = Box::pin(
        host.leases
            .controller_withdrawn(&session, "fixture-owner", second_proof)
            .unwrap(),
    );
    host.detach_stream(&session, &first);
    assert!((&mut new).now_or_never().is_none());
    let (ready, parked) = tokio::sync::oneshot::channel();
    let waiter = tokio::spawn(async move {
        assert!(futures_util::poll!(&mut new).is_pending());
        ready.send(()).unwrap();
        new.await;
    });
    parked.await.unwrap();
    host.detach_stream(&session, &second);
    tokio::time::timeout(std::time::Duration::from_secs(3), waiter)
        .await
        .unwrap()
        .unwrap();
}

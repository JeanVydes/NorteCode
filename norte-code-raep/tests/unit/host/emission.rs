//! Exclusive session writers retain accepted work even after caller cancellation.
use super::{Writer, Writers};
use std::sync::Arc;

fn frame() -> raep_types::Envelope<serde_json::Value> {
    raep_types::Envelope::new(
        raep_types::FrameType::Standard(raep_types::StandardFrameType::Ack),
        serde_json::Value::Null,
        0,
    )
}

#[tokio::test]
async fn a_sessions_writer_is_the_same_one_for_every_emitter() {
    let writers = Arc::new(Writers::default());
    let first = Writer::of(&writers, "session", |_, _| async {}).expect("first");
    let second = Writer::of(&writers, "session", |_, _| async {
        panic!("duplicate writer")
    })
    .expect("second");
    assert!(Arc::ptr_eq(&first.inner, &second.inner));
    let other = Writer::of(&writers, "other", |_, _| async {}).expect("other");
    assert!(!Arc::ptr_eq(&first.inner, &other.inner));
}

#[tokio::test]
async fn cancelled_emitters_and_shutdown_waiters_do_not_lose_accepted_frames() {
    use norte_code_core::replay::ReplayJournal;
    let registry = Arc::new(Writers::default());
    let state = Arc::new(tokio::sync::Mutex::new(super::ProtocolJournal::default()));
    let replay: Arc<dyn ReplayJournal> =
        Arc::new(norte_code_store_memory::MemoryReplayJournal::new(32_768));
    let (events, mut observed) = tokio::sync::broadcast::channel(4);
    // Barrier before sequencing/persistence: enqueue both frames and cancel
    // their callers without waiting on a clock or forcing storage failures.
    let barrier = state.lock().await;
    let first = Writer::of(&registry, "session", |queue, closing| {
        super::start_writer(
            "session".into(),
            queue,
            closing,
            Arc::clone(&state),
            Arc::clone(&replay),
            events,
        )
    })
    .expect("writer");
    let original = Arc::downgrade(&first.inner);
    {
        let mut submit = std::pin::pin!(first.emit(frame()));
        assert!(futures_util::poll!(&mut submit).is_pending());
    }
    drop(first);
    let next = Writer::of(&registry, "session", |_, _| async {
        panic!("duplicate writer")
    })
    .expect("existing");
    assert!(Arc::ptr_eq(
        &next.inner,
        &original.upgrade().expect("accepted writer still alive")
    ));
    {
        let mut submit = std::pin::pin!(next.emit(frame()));
        assert!(futures_util::poll!(&mut submit).is_pending());
    }
    registry.close();
    assert!(Writer::of(&registry, "new", |_, _| async {}).is_err());
    assert!(next.emit(frame()).await.is_err());
    {
        let mut drain = std::pin::pin!(registry.shutdown());
        assert!(futures_util::poll!(&mut drain).is_pending());
    }
    drop(barrier);
    tokio::time::timeout(std::time::Duration::from_secs(4), registry.shutdown())
        .await
        .expect("shutdown completed even with retained writer");
    let persisted = replay.after("session", 0).await.expect("replay").frames;
    assert_eq!(
        persisted
            .iter()
            .filter_map(norte_code_core::replay::ReplayFrame::seq)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    for record in persisted {
        assert_eq!(
            record.envelope,
            observed.try_recv().expect("published once")
        );
    }
    assert!(observed.try_recv().is_err());
}

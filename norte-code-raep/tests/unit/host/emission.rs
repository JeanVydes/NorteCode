//! One session, one writer: the invariant the sequence order rests on.

use std::sync::Arc;

use super::Writers;

#[test]
fn a_sessions_writer_is_the_same_one_for_every_emitter() {
    let writers = Writers::default();
    let started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&started);
    let first = Writers::writer_for_tests(&writers, "session", move |_queue| {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    let counter = Arc::clone(&started);
    let second = Writers::writer_for_tests(&writers, "session", move |_queue| {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    assert!(
        Arc::ptr_eq(&first, &second),
        "a second emitter must not start a second writer"
    );
    assert_eq!(started.load(std::sync::atomic::Ordering::SeqCst), 1);
    // And another session gets its own.
    let other = Writers::writer_for_tests(&writers, "other", |_queue| {});
    assert!(!Arc::ptr_eq(&first, &other));
}

#[tokio::test]
async fn an_accepted_frame_keeps_its_writer_when_the_waiter_leaves() {
    let writers = Writers::default();
    let (pass_queue, queue) = tokio::sync::oneshot::channel();
    let writer = super::Writer::of(&writers, "session", |queue| {
        assert!(pass_queue.send(queue).is_ok());
    });
    let mut queue = queue.await.expect("queue");
    let original = Arc::downgrade(&writer.inner);
    let waiter = tokio::spawn(async move {
        writer
            .emit(raep_types::Envelope::new(
                raep_types::FrameType::Standard(raep_types::StandardFrameType::Ack),
                serde_json::Value::Null,
                0,
            ))
            .await
    });
    let accepted = queue.recv().await.expect("accepted frame");
    waiter.abort();
    let _ = waiter.await;
    let next = writers.writer_for_tests("session", |_| panic!("a second writer was started"));
    assert!(Arc::ptr_eq(
        &next,
        &original.upgrade().expect("active writer")
    ));
    drop(accepted);
    drop(next);
    assert!(original.upgrade().is_none());
}

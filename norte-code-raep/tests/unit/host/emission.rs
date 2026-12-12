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
    let registry = Arc::new(Writers::default());
    let state = Arc::new(tokio::sync::Mutex::new(super::ProtocolJournal::default()));
    let replay: Arc<dyn ReplayJournal> =
        Arc::new(norte_code_store_memory::MemoryReplayJournal::new(32_768));
    let events = super::LiveDelivery::new(4);
    let mut observed = events.subscribe();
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

use norte_code_core::replay::{ReplayError, ReplayFrame, ReplayJournal, ReplayWindow};
use norte_code_store_memory::MemoryReplayJournal;
use std::sync::atomic::{AtomicBool, Ordering};
struct FailOnce(MemoryReplayJournal, AtomicBool);
#[async_trait::async_trait]
impl ReplayJournal for FailOnce {
    async fn append(&self, f: &ReplayFrame) -> Result<(), ReplayError> {
        if f.session == "broken" && self.1.swap(false, Ordering::AcqRel) {
            return Err(ReplayError::Backend("injected reject-before-append".into()));
        }
        self.0.append(f).await
    }
    async fn after_bounded(
        &self,
        s: &str,
        n: u64,
        limit: std::num::NonZeroUsize,
    ) -> Result<ReplayWindow, ReplayError> {
        self.0.after_bounded(s, n, limit).await
    }
    async fn last_seq(&self, s: &str) -> Result<Option<u64>, ReplayError> {
        self.0.last_seq(s).await
    }
    async fn total(&self) -> Result<(u64, u64), ReplayError> {
        self.0.total().await
    }
    async fn remove(&self, s: &str) -> Result<(), ReplayError> {
        self.0.remove(s).await
    }
    async fn clear(&self) -> Result<(), ReplayError> {
        self.0.clear().await
    }
}

/// A failing append must not be published or stop writers belonging to other sessions.
#[tokio::test]
async fn journal_failure_is_scoped_and_recovered_in_publication_order() {
    let writers = Arc::new(Writers::default());
    let journal: Arc<dyn ReplayJournal> = Arc::new(FailOnce(
        MemoryReplayJournal::new(16_384),
        AtomicBool::new(true),
    ));
    let state = Arc::new(tokio::sync::Mutex::new(super::ProtocolJournal::default()));
    let live = super::LiveDelivery::new(8);
    let mut rx = live.subscribe();
    let create = |s: &'static str| {
        Writer::of(&writers, s, |q, c| {
            super::start_writer(
                s.into(),
                q,
                c,
                Arc::clone(&state),
                Arc::clone(&journal),
                live.clone(),
            )
        })
        .expect("writer")
    };
    let broken = create("broken");
    let healthy = create("healthy");
    let named = |session: &str, body: &str| {
        let mut f = frame();
        f.session_id = session.into();
        f.payload = serde_json::Value::String(body.into());
        f
    };
    let mut terminal = named("broken", "not durable");
    terminal.kind =
        raep_types::FrameType::Standard(raep_types::StandardFrameType::TurnStateChanged);
    terminal.payload = serde_json::json!({"state":"COMPLETED"});
    assert!(broken.emit(terminal).await.is_err());
    // No subsequent input or appended frame is needed to wake a tailing viewer.
    let control = rx.try_recv().expect("immediate recovery control");
    assert_eq!(control.session_id, "broken");
    assert_eq!(control.seq, None);
    assert_eq!(
        control.kind,
        raep_types::FrameType::Standard(raep_types::StandardFrameType::Error)
    );
    assert_eq!(
        control.payload["code"],
        norte_code_wire::ErrorCode::ReplayUnavailable.to_string()
    );
    let persisted = journal.after("broken", 0).await.expect("replay").frames;
    assert_eq!(persisted.len(), 0, "a failed append must not be durable");
    assert!(rx.try_recv().is_err());
    assert!(state.lock().await.publication_gaps.contains("broken"));
    let other = healthy
        .emit(named("healthy", "healthy content"))
        .await
        .expect("unaffected");
    assert_eq!(rx.try_recv().expect("healthy published"), other);
    assert_eq!(other.seq, Some(1));
    let next = broken
        .emit(named("broken", "next durable"))
        .await
        .expect("recovered");
    let barrier = rx.try_recv().expect("signal to resync");
    assert_eq!(barrier.session_id, "broken");
    assert_eq!(
        barrier.payload["code"],
        norte_code_wire::ErrorCode::ReplayUnavailable.to_string()
    );
    assert_eq!(barrier.seq, Some(1));
    assert_eq!(next.seq, Some(2));
    assert_eq!(rx.try_recv().expect("after barrier"), next);
    assert_eq!(
        journal
            .after("broken", 0)
            .await
            .expect("durable view")
            .frames
            .into_iter()
            .map(|f| f.envelope)
            .collect::<Vec<_>>(),
        [barrier, next]
    );
    assert!(!state.lock().await.publication_gaps.contains("broken"));
    writers.shutdown().await;
}

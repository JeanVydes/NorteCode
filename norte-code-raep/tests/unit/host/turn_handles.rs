//! Turn tasks are released when they finish.

use super::TurnHandles;
use std::sync::Arc;

#[tokio::test]
async fn finishing_a_turn_removes_only_its_task() {
    let handles = Arc::new(TurnHandles::default());
    let (end, wait) = tokio::sync::oneshot::channel::<()>();
    handles.spawn(async move {
        let _ = wait.await;
    });
    handles.spawn(std::future::pending());
    assert_eq!(handles.len(), 2);
    end.send(()).expect("task alive");
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while handles.len() != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("finished task removed");
    handles.abort_all().await;
}

#[tokio::test]
async fn clearing_waits_until_every_turn_task_is_cancelled() {
    let handles = Arc::new(TurnHandles::default());
    let (stopped_tx, mut stopped_rx) = tokio::sync::mpsc::unbounded_channel();
    handles.spawn(async move {
        let _guard = DropSignal(stopped_tx);
        std::future::pending::<()>().await;
    });
    tokio::task::yield_now().await;

    handles.abort_all().await;

    assert_eq!(stopped_rx.try_recv(), Ok(()));
    assert_eq!(handles.len(), 0);
}

#[tokio::test]
async fn shutdown_rejects_work_even_after_all_handles_are_gone() {
    let handles = Arc::new(TurnHandles::default());
    handles.shutdown().await;
    let (started, observed) = tokio::sync::oneshot::channel();
    handles.spawn(async move {
        let _ = started.send(());
    });
    assert!(observed.await.is_err());
    assert_eq!(handles.len(), 0);
}

struct DropSignal(tokio::sync::mpsc::UnboundedSender<()>);

impl Drop for DropSignal {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

#[tokio::test]
async fn scheduled_steering_survives_a_cancelled_shutdown_waiter() {
    let handles = Arc::new(TurnHandles::default());
    let (release, ready) = tokio::sync::oneshot::channel::<()>();
    let (completed, result) = tokio::sync::oneshot::channel::<()>();
    let runtime = tokio::runtime::Handle::current();
    assert!(handles.steer_on(&runtime, async move {
        let _ = ready.await;
        let _ = completed.send(());
    }));
    {
        let mut shutdown = std::pin::pin!(handles.shutdown());
        assert!(futures_util::poll!(&mut shutdown).is_pending());
    }
    assert!(!handles.steer_on(&runtime, async {}));
    let mut resumed = std::pin::pin!(handles.shutdown());
    assert!(futures_util::poll!(&mut resumed).is_pending());
    release.send(()).expect("admitted");
    resumed.await;
    result.await.expect("admitted work settled before shutdown");
    assert_eq!(handles.len(), 0);
}

#[tokio::test]
async fn cancelling_a_host_shutdown_keeps_its_ordered_drain_running() {
    use crate::host::emission::{Writer, Writers};
    let turns = Arc::new(TurnHandles::default());
    let writers = Arc::new(Writers::default());
    let admission = super::Shutdown::default();
    let (release, accepted) = tokio::sync::oneshot::channel::<()>();
    let (finished, receipt) = tokio::sync::oneshot::channel();
    let during_steer = Arc::clone(&writers);
    assert!(
        turns.steer_on(&tokio::runtime::Handle::current(), async move {
            let _ = accepted.await;
            // Even after shutdown was started and its client stopped waiting,
            // the final output of already-admitted steering may enter the writer.
            let writer = Writer::of(&during_steer, "session", |_, _| async {});
            let _ = finished.send(writer.is_ok());
        })
    );
    {
        let mut first = std::pin::pin!(admission.wait(&turns, &writers));
        assert!(futures_util::poll!(&mut first).is_pending());
    }
    assert!(!turns.steer_on(&tokio::runtime::Handle::current(), async {}));
    release.send(()).expect("admitted steer");
    assert!(receipt.await.expect("steer attempted"));
    admission.wait(&turns, &writers).await;
    assert!(Writer::of(&writers, "session", |_, _| async {}).is_err());
}

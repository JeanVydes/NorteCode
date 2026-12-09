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

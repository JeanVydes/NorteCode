use super::*;

#[tokio::test]
async fn applied_row_does_not_rearm_after_unknown_outcome() {
    let (mut model, mut tree, id, target, answer) = super::super::tests::fixture();
    let apply = mount(&mut model, &tree, &id, 0).unwrap();
    let mut run = Run {
        worker: Some(Worker(tokio::spawn(async move {
            assert!(apply(answer).await);
            Err(PromptError::OutcomeUnknown)
        }))),
        ..Run::default()
    };
    tokio::time::timeout(Duration::from_secs(2), async {
        while run.worker.is_some() {
            tokio::task::yield_now().await;
            run.fold(&mut model, &mut tree, &target, &id).unwrap();
        }
    })
    .await
    .unwrap();
    assert!(matches!(
        model.session().projection,
        Some(Projection::Applied { .. })
    ));
    assert_eq!(model.session().prompt_status, Some(UNKNOWN));
    assert_eq!(run.completed, 0);
    assert_eq!(run.close().await, Err(UNKNOWN));
}

#[tokio::test]
async fn cancel_is_explicit_once_and_never_a_consequence_of_dropping_a_tab() {
    let (mut model, tree, id, _, _) = super::super::tests::fixture();
    let _apply = mount(&mut model, &tree, &id, 0).unwrap();
    let (stop, signal) = oneshot::channel();
    let (submit, _prompt) = oneshot::channel();
    if let Some(Projection::Waiting { cancel, input, .. }) = &mut model.session_mut().projection {
        *cancel = Some(stop);
        *input = Some(submit);
    }
    assert!(!super::super::request_cancel(&mut model));
    if let Some(Projection::Waiting { input, .. }) = &mut model.session_mut().projection {
        input.take().unwrap().send("submitted".into()).unwrap();
    }
    assert!(super::super::request_cancel(&mut model));
    assert!(!super::super::request_cancel(&mut model));
    assert!(cancel_signal(signal).now_or_never().is_some());
    let (dropped, closed) = oneshot::channel();
    drop(dropped);
    assert!(cancel_signal(closed).now_or_never().is_none());
}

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
    assert_eq!(model.session().local_status, Some(UNKNOWN));
    assert_eq!(run.completed, 0);
    assert_eq!(run.close().await, Err(UNKNOWN));
}

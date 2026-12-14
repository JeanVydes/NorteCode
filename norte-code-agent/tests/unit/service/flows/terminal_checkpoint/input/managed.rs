//! An ordinary root retains one execution even across service reconstruction.
use super::*;

#[tokio::test]
async fn managed_input_survives_reopen_without_second_inference() {
    let store = Arc::new(SqliteStore::in_memory().await.unwrap());
    let model =
        Arc::new(ScriptedModel::new(scripted_model().reference().clone()).turn_text("done"));
    let mut profile = closed_profile();
    profile.retry.max_attempts = 1;
    let service = Arc::new(fixture_with_profile(&store, &model, profile.clone()).await);
    let key = service.start_session(Some("named".into())).await.unwrap();
    // The stricter embedding must still reject this profile before reservation.
    assert!(matches!(
        retry(&service, &key).await,
        Err(SubmitError::Denied)
    ));
    let (tx, rx) = oneshot::channel();
    let execution = service
        .submit_session_input(key.clone(), "same".into(), identity(), move |id, reader| {
            assert!(tx.send((id, reader)).is_ok());
        })
        .await
        .unwrap();
    let (id, reader) = timeout(WAIT, rx).await.unwrap().unwrap();
    assert_eq!(execution, id);
    let mut cursor = None;
    loop {
        let (next, fact) = timeout(WAIT, reader.next(cursor))
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        cursor = Some(next);
        if let TurnFact::Finished {
            committed,
            error,
            cancelled,
            ..
        } = fact
        {
            assert!(committed && error.is_none() && !cancelled);
            break;
        }
    }
    service.shutdown().await.unwrap();
    drop(service);
    let reopened = Arc::new(fixture_with_profile(&store, &model, profile.clone()).await);
    let retried = reopened
        .submit_session_input(key, "same".into(), identity(), |_, _| {
            panic!("second runner")
        })
        .await
        .unwrap();
    assert_eq!(retried, execution);
    assert_eq!(model.requests().len(), 1);
    reopened.shutdown().await.unwrap();
}

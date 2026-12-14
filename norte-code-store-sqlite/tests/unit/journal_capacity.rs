//! Charge every reserved outcome even before settlement. No live receipt may
//! be evicted to make room, including when the final slot records a failure.
use super::*;

const PROFILE: Policy = Policy {
    value_bytes: 128 * 1024,
    events: 2_000,
    replay_bytes: 8 * 1024 * 1024,
    operations: 128,
    pending_items: 128,
    pending_bytes: 16 * 1024 * 1024,
    receipt_retention: Duration::from_millis(20),
};

fn failure(bytes: usize) -> Response {
    Response::Rejected(ProtocolError::new(
        ErrorCode::Standard(StandardErrorCode::BackendFailure),
        "x".repeat(bytes),
    ))
}

#[tokio::test]
async fn every_reserved_slot_can_settle_at_the_value_limit() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.map_err(backend)?;
    let journal = Journal::create_with(&store, || 10, PROFILE).await?;
    let token = journal.acquire(SESSION, "owner", 100).await?.fencing_token;
    let operations: Vec<_> = (0..PROFILE.operations)
        .map(|i| submission(&format!("slot-{i}")))
        .collect();
    for request in &operations {
        reserve(&journal, request, token).await?;
    }
    let overflow = submission("overflow");
    let full = Err(Error::Capacity {
        max: PROFILE.operations,
    });
    assert_eq!(journal.reserve_operation(&overflow, token).await, full);
    let padding = PROFILE
        .value_bytes
        .checked_sub(encode(&failure(0))?.len())
        .expect("fits");
    let outcome = failure(padding);
    assert_eq!(encode(&outcome)?.len(), PROFILE.value_bytes);
    let last = operations.last().expect("final slot");
    let oversized = failure(padding.checked_add(1).expect("fixture"));
    assert!(matches!(
        journal
            .settle_operation(last.into(), &oversized, 100, token)
            .await,
        Err(Error::Integrity(_))
    ));
    assert_eq!(
        journal.reserve_operation(last, token).await?,
        Admission::InFlight
    );
    for request in &operations {
        journal
            .settle_operation(request.into(), &outcome, 100, token)
            .await?;
    }
    drop(journal);
    let reopened = Journal::open_with(&store, || 11, PROFILE).await?;
    assert_eq!(reopened.reserve_operation(&overflow, token).await, full);
    let replayed = Admission::Replayed {
        outcome: Box::new(outcome),
    };
    for request in [operations.first().expect("first"), last] {
        assert_eq!(reopened.reserve_operation(request, token).await?, replayed);
    }
    Ok(())
}

#[tokio::test]
async fn expired_receipt_and_its_replacement_share_one_transaction() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.map_err(backend)?;
    let journal = Journal::create_with(&store, || 10, PROFILE).await?;
    let token = journal.acquire(SESSION, "owner", 100).await?.fencing_token;
    let mut request = submission("retry");
    reserve(&journal, &request, token).await?;
    let outcome = failure(10);
    journal
        .settle_operation((&request).into(), &outcome, 100, token)
        .await?;
    let replayed = Admission::Replayed {
        outcome: Box::new(outcome),
    };
    let admit = async |r: &OperationReservation| journal.reserve_operation(r, token).await;
    request.now_millis = 120;
    for retention_millis in [0, 19, 21] {
        let wrong = OperationReservation {
            now_millis: 122,
            retention_millis,
            ..request.clone()
        };
        assert!(matches!(admit(&wrong).await, Err(Error::Integrity(_))));
        assert_eq!(admit(&request).await?, replayed);
    }
    store
        .execute(
            "CREATE TRIGGER reject_readmission AFTER INSERT ON raep_journal_operations
         BEGIN SELECT RAISE(ABORT, 'fixture'); END",
            vec![],
        )
        .await
        .map_err(backend)?;
    let expired = OperationReservation {
        now_millis: 121,
        ..request.clone()
    };
    assert!(matches!(admit(&expired).await, Err(Error::Backend(_))));
    assert_eq!(admit(&request).await?, replayed);
    store
        .execute("DROP TRIGGER reject_readmission", vec![])
        .await
        .map_err(backend)?;
    assert_eq!(admit(&expired).await?, Admission::Reserved);
    assert_eq!(admit(&expired).await?, Admission::InFlight);
    Ok(())
}

#[tokio::test]
async fn configured_suffix_survives_reopen_beyond_fixture_sizes() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.map_err(backend)?;
    let journal = Journal::create_with(&store, || 10, PROFILE).await?;
    let token = journal.acquire(SESSION, "owner", 100).await?.fencing_token;
    let (stream, _) = journal.head(SESSION, token).await?;
    let request = submission("stream");
    reserve(&journal, &request, token).await?;
    let id = ExecutionId::generate();
    let started = Response::Accepted(ExecutionAccepted {
        execution: id.clone(),
    });
    journal
        .settle_operation((&request).into(), &started, 100, token)
        .await?;
    let mut expected = Vec::new();
    for n in 1..=257 {
        let event = Event::Execution(ExecutionObservationPayload {
            execution_id: id.clone(),
            observation: ExecutionObservation::UnknownState {
                state: n.to_string(),
            },
        });
        let next = entry(&request, &stream, n, event);
        journal.append(&next, token).await?;
        expected.push(next);
    }
    drop(journal);
    let reopened = Journal::open_with(&store, || 11, PROFILE).await?;
    let recovered = reopened
        .recover(
            SESSION,
            PROFILE.events,
            PROFILE.replay_bytes,
            PROFILE.operations,
            token,
        )
        .await?;
    assert_eq!(recovered.high_water, 257);
    assert_eq!(recovered.entries, expected);
    Ok(())
}

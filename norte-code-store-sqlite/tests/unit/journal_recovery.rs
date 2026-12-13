//! Reopen a disposable journal without constructing or calling a host.

use super::*;

const BUDGET: usize = 65_536;

async fn accepted(
    journal: &Journal<impl Fn() -> i64 + Sync>,
    token: u64,
) -> Result<(OperationReservation, ExecutionId), Error> {
    let r = submission("accepted");
    reserve(journal, &r, token).await?;
    let id = ExecutionId::generate();
    let outcome = Response::Accepted(ExecutionAccepted {
        execution: id.clone(),
    });
    journal
        .settle_operation((&r).into(), &outcome, 100, token)
        .await?;
    Ok((r, id))
}

#[tokio::test]
async fn reopen_preserves_pending_work_and_reading_a_short_tail_never_trims() -> Result<(), Error> {
    let directory = std::env::temp_dir().join(format!("norte-recover-{}", uuid::Uuid::new_v4()));
    let file = directory.join("journal.db");
    let prepared = submission("interrupted");
    let (stream, token, tail, pending) = {
        let store = SqliteStore::open(&file).await.expect("open");
        let journal = Journal::create(&store, || 10).await?;
        let token = journal.acquire(SESSION, "before", 50).await?.fencing_token;
        let initial = journal.recover(SESSION, 4, BUDGET, 2, token).await?;
        assert_eq!(initial.high_water, 0);
        assert_eq!(initial.entries, [] as [raep_ports::JournalEntry; 0]);
        let stream = initial.stream;
        let (r, id) = accepted(&journal, token).await?;
        let mut tail = Vec::new();
        for n in 1..=5 {
            let event = if n == 1 {
                phase(&id, Phase::Active)
            } else {
                Event::Execution(ExecutionObservationPayload {
                    execution_id: id.clone(),
                    observation: ExecutionObservation::UnknownState {
                        state: format!("café\n{n}"),
                    },
                })
            };
            let next = entry(&r, &stream, n, event);
            journal.append(&next, token).await?;
            if n > 1 {
                tail.push(next);
            }
        }
        reserve(&journal, &prepared, token).await?;
        let pending = journal.pending_work(SESSION, 1, token).await?;
        (stream, token, tail, pending)
    };
    let store = SqliteStore::open(&file).await.expect("reopen");
    let journal = Journal::open(&store, || 60).await?;
    let next = journal.acquire(SESSION, "after", 50).await?.fencing_token;
    assert!(matches!(
        journal.recover(SESSION, 1, BUDGET, 2, token).await,
        Err(Error::StaleOwner { .. })
    ));
    let inspect = async || journal.reserve_operation(&prepared, next).await;
    assert_eq!(inspect().await?, Admission::InFlight);
    let newest = tail.last().expect("retained event");
    let bytes = encode(&newest.envelope)?.len();
    let short = journal.recover(SESSION, 4, bytes, 2, next).await?;
    assert_eq!(short.entries.as_slice(), std::slice::from_ref(newest));
    assert_eq!(short.pending_submissions, pending.submissions);
    assert_eq!(short.pending_executions, pending.executions);
    assert!(
        matches!(short.pending_executions.as_slice(), [p] if p.cursor == newest.cursor
        && p.last_lifecycle == Some(Phase::Active))
    );
    assert_eq!(inspect().await?, Admission::Indeterminate);
    let all = journal
        .recover(SESSION, usize::MAX, BUDGET, usize::MAX, next)
        .await?;
    assert_eq!(all.stream, stream);
    assert_eq!(all.high_water, 5);
    assert_eq!(all.entries, tail);
    assert_eq!(journal.recover(SESSION, 1, BUDGET, 2, next).await?, short);
    drop((journal, store));
    let _ = std::fs::remove_dir_all(directory);
    Ok(())
}

#[tokio::test]
async fn limits_and_corruption_leave_flight_untouched() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.expect("open");
    let (journal, token, stream) = setup(&store, || 10).await?;
    let (r, id) = accepted(&journal, token).await?;
    let first = entry(&r, &stream, 1, phase(&id, Phase::Active));
    let second = entry(&r, &stream, 2, phase(&id, Phase::Cancelling));
    journal.append(&first, token).await?;
    journal.append(&second, token).await?;
    let prepared = submission("waiting");
    reserve(&journal, &prepared, token).await?;
    let assert_unmodified = async || -> Result<(), Error> {
        let status = journal.reserve_operation(&prepared, token).await?;
        assert_eq!(status, Admission::InFlight);
        assert_eq!(journal.head(SESSION, token).await?.1, 2);
        Ok(())
    };
    let recover = async || journal.recover(SESSION, 4, BUDGET, 2, token).await;
    let small = encode(&second.envelope)?
        .len()
        .checked_sub(1)
        .expect("envelope");
    for (count, bytes, operations, max) in [
        (0, BUDGET, 2, 0),
        (4, 0, 2, 0),
        (4, BUDGET, 0, 0),
        (4, BUDGET, 1, 1),
        (4, small, 2, small),
    ] {
        let result = journal
            .recover(SESSION, count, bytes, operations, token)
            .await;
        assert_eq!(result, Err(Error::RecoveryLimit { max }));
        assert_unmodified().await?;
    }
    // Keep valid JSON and legal types; the envelope must still agree with its index.
    for mut wrong in [first.clone(), second.clone()] {
        if wrong.sequence() == 1 {
            wrong.envelope.header.metadata.position.stream = StreamId::generate();
        } else {
            wrong.envelope.header.metadata.session = SessionId::generate();
        }
        store
            .execute(
                "UPDATE raep_journal_entries SET envelope = ? WHERE seq = ?",
                vec![encode(&wrong.envelope)?.into(), encoded(wrong.sequence())],
            )
            .await
            .map_err(backend)?;
        assert!(matches!(recover().await, Err(Error::Integrity(_))));
        assert_unmodified().await?;
        let original = if wrong.sequence() == 1 {
            &first
        } else {
            &second
        };
        store
            .execute(
                "UPDATE raep_journal_entries SET envelope = ? WHERE seq = ?",
                vec![
                    encode(&original.envelope)?.into(),
                    encoded(original.sequence()),
                ],
            )
            .await
            .map_err(backend)?;
    }
    store
        .execute(
            "CREATE TRIGGER abort_recovery AFTER UPDATE OF phase ON raep_journal_operations
       BEGIN SELECT RAISE(ABORT, 'fixture'); END",
            vec![],
        )
        .await
        .map_err(backend)?;
    assert!(matches!(recover().await, Err(Error::Backend(_))));
    assert_unmodified().await?;
    store
        .execute("DROP TRIGGER abort_recovery", vec![])
        .await
        .map_err(backend)?;
    store
        .execute(
            "DELETE FROM raep_journal_entries WHERE seq = ?",
            vec![encoded(1)],
        )
        .await
        .map_err(backend)?;
    assert!(matches!(recover().await, Err(Error::Integrity(_))));
    assert_unmodified().await?;
    Ok(())
}

#[tokio::test]
async fn independent_challenge_bound_and_corrupt_pending_fail_closed() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.expect("open");
    let (journal, token, stream) = setup(&store, || 10).await?;
    let (r, id) = accepted(&journal, token).await?;
    let waiting = submission("waiting");
    reserve(&journal, &waiting, token).await?;
    for n in 1..=3 {
        let event = Event::Interaction(Observed {
            execution: id.clone(),
            value: InteractionEvent::Opened(InteractionOpened {
                id: InteractionId::generate(),
                expires_at_ms: 500,
                request: InteractionRequest::Approval("fixture".into()),
            }),
        });
        journal.append(&entry(&r, &stream, n, event), token).await?;
    }
    assert_eq!(
        journal.recover(SESSION, 4, BUDGET, 2, token).await,
        Err(Error::RecoveryLimit { max: 2 })
    );
    assert_eq!(
        journal.reserve_operation(&waiting, token).await?,
        Admission::InFlight
    );
    store
        .execute(
            "UPDATE raep_journal_operations SET checkpoint = X'00' WHERE execution IS NOT NULL",
            vec![],
        )
        .await
        .map_err(backend)?;
    assert!(matches!(
        journal.recover(SESSION, 4, BUDGET, 3, token).await,
        Err(Error::Integrity(_))
    ));
    assert_eq!(
        journal.reserve_operation(&waiting, token).await?,
        Admission::InFlight
    );
    Ok(())
}

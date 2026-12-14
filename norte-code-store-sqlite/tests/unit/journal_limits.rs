//! Storage-policy checks use the same writer and operation receipts as the
//! conformance fixture. No other host or listener is installed.
use super::*;
use crate::journal::Policy;
use std::time::Duration;

#[path = "journal_capacity.rs"]
mod capacity;
#[path = "journal_quarantine.rs"]
mod quarantine;

#[tokio::test]
async fn incompatible_profiles_do_not_change_admission_or_generation() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.map_err(backend)?;
    let p = Policy {
        value_bytes: 4096,
        events: 8,
        replay_bytes: 8192,
        operations: 6,
        pending_items: 3,
        pending_bytes: 8192,
        receipt_retention: Duration::from_millis(20),
    };
    for bad in [
        Policy { events: 0, ..p },
        Policy {
            receipt_retention: Duration::ZERO,
            ..p
        },
        Policy {
            receipt_retention: Duration::MAX,
            ..p
        },
        Policy {
            receipt_retention: Duration::from_micros(1500),
            ..p
        },
        Policy {
            value_bytes: 2 * 1024 * 1024,
            operations: 1024,
            ..p
        },
        Policy {
            pending_items: 7,
            ..p
        },
        Policy {
            replay_bytes: usize::MAX,
            ..p
        },
    ] {
        assert!(matches!(
            Journal::create_with(&store, || 10, bad).await,
            Err(Error::Integrity(_))
        ));
    }
    let journal = Journal::create_with(&store, || 10, p).await?;
    let lease = journal.acquire(SESSION, "owner", 100).await?;
    let token = lease.fencing_token;
    let head = journal.head(SESSION, token).await?;
    let request = submission("waiting");
    reserve(&journal, &request, token).await?;
    let before = journal.pending_work(SESSION, 1, token).await?;
    drop(journal);
    for other in [
        Policy {
            value_bytes: 2048,
            ..p
        },
        Policy { events: 9, ..p },
        Policy {
            receipt_retention: Duration::from_millis(19),
            ..p
        },
        Policy {
            receipt_retention: Duration::from_millis(21),
            ..p
        },
        Policy {
            replay_bytes: 4096,
            ..p
        },
        Policy { operations: 4, ..p },
        Policy {
            pending_items: 2,
            ..p
        },
        Policy {
            pending_bytes: 16384,
            ..p
        },
    ] {
        assert!(matches!(
            Journal::open_with(&store, || 11, other).await,
            Err(Error::Integrity(_))
        ));
    }
    let reopened = Journal::open_with(&store, || 11, p).await?;
    assert_eq!(reopened.head(SESSION, token).await?, head);
    assert_eq!(reopened.pending_work(SESSION, 1, token).await?, before);
    assert_eq!(
        reopened.reserve_operation(&request, token).await?,
        Admission::InFlight
    );
    reopened.release(&lease).await?;
    assert_eq!(
        reopened.acquire(SESSION, "next", 100).await?.fencing_token,
        token.checked_add(1).expect("fixture")
    );
    Ok(())
}

fn text_request(id: &str) -> OperationReservation {
    let mut r = submission(id);
    if let OperationIntent::Submission { input, .. } = &mut r.intent {
        input.content = Content::new(vec![ContentPart::Text("x".repeat(1024))]).expect("content");
    }
    r
}

#[tokio::test]
async fn prepared_bytes_are_charged_together_before_projection_and_rollback() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.map_err(backend)?;
    let p = Policy {
        value_bytes: 4096,
        pending_bytes: 2048,
        ..Policy::default()
    };
    let journal = Journal::create_with(&store, || 10, p).await?;
    let token = journal.acquire(SESSION, "owner", 100).await?.fencing_token;
    let one = text_request("one");
    let mut two = text_request("two");
    reserve(&journal, &one, token).await?;
    let before = journal.pending_work(SESSION, 2, token).await?;
    assert_eq!(
        journal.reserve_operation(&two, token).await,
        Err(Error::Capacity {
            max: p.pending_bytes
        })
    );
    assert_eq!(journal.pending_work(SESSION, 2, token).await?, before);
    two.allow_effect = false;
    assert_eq!(
        journal.reserve_operation(&two, token).await?,
        Admission::EffectLimit
    );
    // Invalid JSON that fits the individual value limit. The aggregate budget
    // must fail first, without decoding it or converting flight to uncertain.
    store
        .execute(
            "UPDATE raep_journal_operations SET prepared = zeroblob(2048)",
            vec![],
        )
        .await
        .map_err(backend)?;
    assert_eq!(
        journal.pending_work(SESSION, 2, token).await,
        Err(Error::Capacity {
            max: p.pending_bytes
        })
    );
    assert_eq!(
        journal.recover(SESSION, 4, 8192, 2, token).await,
        Err(Error::Capacity {
            max: p.pending_bytes
        })
    );
    assert_eq!(
        journal.reserve_operation(&one, token).await?,
        Admission::InFlight
    );
    Ok(())
}

#[tokio::test]
async fn one_pending_slot_per_list_is_not_one_total_receipt() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.map_err(backend)?;
    let p = Policy {
        operations: 2,
        pending_items: 1,
        ..Policy::default()
    };
    let journal = Journal::create_with(&store, || 10, p).await?;
    let token = journal.acquire(SESSION, "owner", 100).await?.fencing_token;
    let first = submission("first");
    let second = submission("second");
    reserve(&journal, &first, token).await?;
    assert_eq!(
        journal.reserve_operation(&second, token).await,
        Err(Error::Capacity { max: 1 })
    );
    let started = Response::Accepted(ExecutionAccepted {
        execution: ExecutionId::generate(),
    });
    journal
        .settle_operation((&first).into(), &started, 100, token)
        .await?;
    reserve(&journal, &second, token).await?;
    let work = journal.pending_work(SESSION, 1, token).await?;
    assert_eq!((work.submissions.len(), work.executions.len()), (1, 1));
    let another = Response::Accepted(ExecutionAccepted {
        execution: ExecutionId::generate(),
    });
    assert_eq!(
        journal
            .settle_operation((&second).into(), &another, 100, token)
            .await,
        Err(Error::Capacity { max: 1 })
    );
    assert_eq!(journal.pending_work(SESSION, 1, token).await?, work);
    assert_eq!(
        journal.reserve_operation(&first, token).await?,
        Admission::Replayed {
            outcome: Box::new(started)
        }
    );
    assert_eq!(
        journal.reserve_operation(&submission("third"), token).await,
        Err(Error::Capacity { max: 2 })
    );
    Ok(())
}

#[tokio::test]
async fn physical_eviction_and_rejected_append_preserve_the_exact_cursor() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.map_err(backend)?;
    let policy = Policy {
        events: 8,
        replay_bytes: 2048,
        value_bytes: 4096,
        ..Policy::default()
    };
    let journal = Journal::create_with(&store, || 10, policy).await?;
    let token = journal.acquire(SESSION, "owner", 100).await?.fencing_token;
    let (stream, _) = journal.head(SESSION, token).await?;
    let r = submission("work");
    reserve(&journal, &r, token).await?;
    let id = ExecutionId::generate();
    let started = Response::Accepted(ExecutionAccepted {
        execution: id.clone(),
    });
    journal
        .settle_operation((&r).into(), &started, 100, token)
        .await?;
    let make = |n, bytes| {
        entry(
            &r,
            &stream,
            n,
            Event::Execution(ExecutionObservationPayload {
                execution_id: id.clone(),
                observation: ExecutionObservation::UnknownState {
                    state: "x".repeat(bytes),
                },
            }),
        )
    };
    let first = make(1, 1024);
    let second = make(2, 1024);
    journal.append(&first, token).await?;
    journal.append(&second, token).await?;
    assert!(!stored(&store, &first).await?);
    assert!(stored(&store, &second).await?);
    drop(journal);
    let mut reopened = Journal::open_with(&store, || 11, policy).await?;
    let notifications = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = notifications.clone();
    reopened.terminal = Some(Box::new(move |session, execution, cursor| {
        seen.lock()
            .unwrap()
            .push((session.clone(), execution.clone(), cursor.clone()));
    }));
    let read = async || reopened.recover(SESSION, 8, 8192, 1, token).await;
    let before = read().await?;
    assert_eq!(before.entries.as_slice(), std::slice::from_ref(&second));
    assert!(matches!(before.pending_executions.as_slice(), [p] if p.cursor == second.cursor));
    for (bytes, max) in [(2048, policy.replay_bytes), (4096, policy.value_bytes)] {
        assert_eq!(
            reopened.append(&make(3, bytes), token).await,
            Err(Error::Capacity { max })
        );
        assert_eq!(read().await?, before);
    }
    // advance() clears the pending execution before persist() checks capacity.
    // A rollback must retain both the old checkpoint and the reader charge.
    let terminal = |stop_reason| {
        entry(
            &r,
            &stream,
            3,
            phase(
                &id,
                Phase::Settled {
                    outcome: ExecutionOutcome::Completed { stop_reason },
                },
            ),
        )
    };
    assert!(matches!(
        reopened
            .append(&terminal(Some("x".repeat(2048))), token)
            .await,
        Err(Error::Capacity { .. })
    ));
    assert_eq!(read().await?, before);
    assert!(notifications.lock().unwrap().is_empty());
    let last = terminal(None);
    reopened.append(&last, token).await?;
    assert_eq!(read().await?.pending_executions, Vec::new());
    assert_eq!(
        *notifications.lock().unwrap(),
        vec![(r.session.clone(), id.clone(), last.cursor.unwrap())]
    );
    reopened.remove(SESSION, token).await?;
    assert_eq!(read().await?.high_water, 0);
    Ok(())
}

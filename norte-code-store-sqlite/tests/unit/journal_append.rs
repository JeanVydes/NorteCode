//! One disposable database per test; no production schema or listener.

use super::*;
use crate::journal::encoded;
use raep_ports::{JournalEntry, ObservationCursor};
use raep_types_v2::{
    Envelope, EventPosition, ExecutionLifecycle as Phase, ExecutionObservation,
    ExecutionObservationPayload, ExecutionOutcome, ExtensionEvent, FrameId, Sequence, StreamId,
    StreamPosition, Withheld,
};
use std::sync::atomic::{AtomicI64, Ordering};

const SESSION: &str = "session";

async fn setup<F: Fn() -> i64 + Sync>(
    store: &SqliteStore,
    clock: F,
) -> Result<(Journal<F>, u64, StreamId), Error> {
    let journal = test_journal(store, clock).await?;
    journal
        .db
        .execute_unprepared(include_str!("journal_append.sql"))
        .await
        .map_err(backend)?;
    let token = journal.acquire(SESSION, "first", 50).await?.fencing_token;
    let (stream, high_water) = journal.head(SESSION, token).await?;
    assert_eq!(high_water, 0);
    Ok((journal, token, stream))
}

fn entry(r: &OperationReservation, stream: &StreamId, n: u64, event: Event) -> JournalEntry {
    let position = EventPosition {
        session: r.session.clone(),
        position: StreamPosition {
            stream: stream.clone(),
            sequence: Sequence::new(n).expect("position"),
        },
        request: None,
    };
    let cursor = event
        .execution()
        .map(|_| ObservationCursor::new(format!("host/{n}")).expect("cursor"));
    JournalEntry {
        envelope: Envelope::new(FrameId::generate(), 1, position, event),
        operation: Some(r.key.clone()),
        cursor,
    }
}

fn phase(id: &ExecutionId, state: Phase) -> Event {
    Event::Execution(ExecutionObservationPayload {
        execution_id: id.clone(),
        observation: ExecutionObservation::Lifecycle(state),
    })
}

async fn reserve(
    journal: &Journal<impl Fn() -> i64 + Sync>,
    r: &OperationReservation,
    token: u64,
) -> Result<(), Error> {
    let decision = journal.reserve_operation(r, token).await?;
    assert_eq!(decision, Admission::Reserved);
    Ok(())
}

async fn stored(store: &SqliteStore, expected: &JournalEntry) -> Result<bool, Error> {
    let operation = expected.operation.as_ref().map(key_bytes).transpose()?;
    let cursor = expected.cursor.as_ref().map(ObservationCursor::as_str);
    let row = store
        .db()
        .query_one_raw(sql(
            "SELECT 1 FROM raep_journal_entries
         WHERE resource = ? AND seq = ? AND envelope = ? AND operation IS ? AND cursor IS ?",
            [
                SESSION.into(),
                encoded(expected.sequence()),
                encode(&expected.envelope)?.into(),
                operation.into(),
                cursor.into(),
            ],
        ))
        .await
        .map_err(backend)?;
    Ok(row.is_some())
}

#[tokio::test]
async fn failed_publication_rolls_back_receipt_checkpoint_entry_and_head() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.expect("open");
    let (journal, token, stream) = setup(&store, || 10).await?;
    let r = submission("call");
    let id = ExecutionId::generate();
    let accepted = Response::Accepted(ExecutionAccepted {
        execution: id.clone(),
    });
    let first = entry(&r, &stream, 1, phase(&id, Phase::Admitted));
    let commit = async |e: &JournalEntry| {
        journal
            .append_and_settle_operation(e, &r.key, &r.fingerprint, &accepted, 100, token)
            .await
    };
    reserve(&journal, &r, token).await?;
    let prepared = journal.pending_work(SESSION, 1, token).await?;
    assert!(matches!(
        journal.append(&first, token).await,
        Err(Error::Integrity(_))
    ));
    let mut wrong = first.clone();
    wrong.operation = Some(session_key(&r, "different"));
    assert!(matches!(commit(&wrong).await, Err(Error::Integrity(_))));
    let another = phase(&ExecutionId::generate(), Phase::Active);
    let wrong = entry(&r, &stream, 1, another);
    assert!(matches!(commit(&wrong).await, Err(Error::Integrity(_))));
    store
        .execute(
            "CREATE TRIGGER fail_head AFTER UPDATE OF high_water ON raep_journal_heads
         BEGIN SELECT RAISE(ABORT, 'fixture'); END",
            vec![],
        )
        .await
        .map_err(backend)?;
    assert!(matches!(commit(&first).await, Err(Error::Backend(_))));
    store
        .execute("DROP TRIGGER fail_head", vec![])
        .await
        .map_err(backend)?;
    assert_eq!(journal.head(SESSION, token).await?.1, 0);
    assert_eq!(journal.pending_work(SESSION, 1, token).await?, prepared);
    assert_eq!(
        journal.reserve_operation(&r, token).await?,
        Admission::InFlight
    );
    assert!(!stored(&store, &first).await?);
    commit(&first).await?;
    assert!(stored(&store, &first).await?);
    let work = journal.pending_work(SESSION, 1, token).await?;
    assert_eq!(work.submissions, [] as [raep_ports::PendingSubmission; 0]);
    assert!(
        matches!(work.executions.as_slice(), [p] if p.key == r.key && p.cursor == first.cursor
        && p.last_lifecycle == Some(Phase::Admitted))
    );
    let replay = journal.reserve_operation(&r, token).await?;
    assert_eq!(
        replay,
        Admission::Replayed {
            outcome: Box::new(accepted)
        }
    );
    Ok(())
}

#[tokio::test]
async fn bad_order_wrong_stream_and_stale_fence_leave_no_holes() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.expect("open");
    let now = AtomicI64::new(10);
    let (journal, token, stream) = setup(&store, || now.load(Ordering::SeqCst)).await?;
    let r = submission("call");
    let id = ExecutionId::generate();
    let accepted = Response::Accepted(ExecutionAccepted {
        execution: id.clone(),
    });
    reserve(&journal, &r, token).await?;
    journal
        .settle_operation((&r).into(), &accepted, 100, token)
        .await?;
    let make = |n| entry(&r, &stream, n, phase(&id, Phase::Active));
    let mut first = make(1);
    first.operation = None;
    let hidden = entry(&r, &stream, 1, Event::Withheld(Withheld {}));
    let wrong = entry(&r, &StreamId::generate(), 1, phase(&id, Phase::Active));
    for bad in [hidden, wrong] {
        let result = journal.append(&bad, token).await;
        assert!(matches!(result, Err(Error::Integrity(_))));
    }
    journal.append(&first, token).await?;
    let prior = journal.pending_work(SESSION, 1, token).await?;
    for sequence in [1, 3] {
        assert_eq!(
            journal.append(&make(sequence), token).await,
            Err(Error::NonContiguous {
                sequence,
                expected: 2
            })
        );
    }
    let second = entry(&r, &stream, 2, phase(&id, Phase::Cancelling));
    let mut cursor = second.clone();
    cursor.cursor.clone_from(&first.cursor);
    let mut operation = second.clone();
    operation.operation = Some(session_key(&r, "unrelated"));
    for bad in [cursor, operation, make(2)] {
        let result = journal.append(&bad, token).await;
        assert!(matches!(result, Err(Error::Integrity(_))));
    }
    now.store(60, Ordering::SeqCst);
    assert_eq!(
        journal.append(&second, token).await,
        Err(Error::StaleOwner {
            fencing_token: token
        })
    );
    let next = journal.acquire(SESSION, "second", 50).await?.fencing_token;
    assert_eq!(journal.head(SESSION, next).await?, (stream, 1));
    assert_eq!(journal.pending_work(SESSION, 1, next).await?, prior);
    journal.append(&second, next).await?;
    assert!(stored(&store, &second).await?);
    Ok(())
}

#[tokio::test]
async fn terminal_only_retires_pending_even_after_eviction() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.expect("open");
    let (journal, token, stream) = setup(&store, || 10).await?;
    let mut r = submission("call");
    let id = ExecutionId::generate();
    let accepted = Response::Accepted(ExecutionAccepted {
        execution: id.clone(),
    });
    reserve(&journal, &r, token).await?;
    journal
        .settle_operation((&r).into(), &accepted, 100, token)
        .await?;
    let first = entry(&r, &stream, 1, phase(&id, Phase::Active));
    journal.append(&first, token).await?;
    let opened = Event::Interaction(Observed {
        execution: id.clone(),
        value: InteractionEvent::Opened(InteractionOpened {
            id: InteractionId::generate(),
            expires_at_ms: 500,
            request: InteractionRequest::Approval("fixture".into()),
        }),
    });
    journal
        .append(&entry(&r, &stream, 2, opened), token)
        .await?;
    for n in 3..=6 {
        let event = Event::Execution(ExecutionObservationPayload {
            execution_id: id.clone(),
            observation: ExecutionObservation::UnknownState {
                state: "busy".into(),
            },
        });
        journal.append(&entry(&r, &stream, n, event), token).await?;
    }
    assert!(!stored(&store, &first).await?);
    let tx = journal.fenced(SESSION, token).await?;
    assert_eq!(challenges(&tx, SESSION).await?.unresolved_count(), 1);
    tx.commit().await.map_err(backend)?;
    let cancel = Phase::Settled {
        outcome: ExecutionOutcome::Cancelled,
    };
    let terminal = entry(&r, &stream, 7, phase(&id, cancel));
    journal.append(&terminal, token).await?;
    let work = journal.pending_work(SESSION, 1, token).await?;
    assert_eq!(work.executions, [] as [raep_ports::PendingExecution; 0]);
    let tx = journal.fenced(SESSION, token).await?;
    assert_eq!(challenges(&tx, SESSION).await?.unresolved_count(), 0);
    tx.commit().await.map_err(backend)?;
    let replay = journal.reserve_operation(&r, token).await?;
    assert_eq!(
        replay,
        Admission::Replayed {
            outcome: Box::new(accepted)
        }
    );
    r.now_millis = 121;
    reserve(&journal, &r, token).await?;
    assert_eq!(journal.head(SESSION, token).await?, (stream, 7));
    Ok(())
}

#[tokio::test]
async fn synchronous_extension_receipt_needs_no_synthetic_execution() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.expect("open");
    let (journal, token, stream) = setup(&store, || 10).await?;
    let contract = OperationContractId {
        name: ExtensionName::new("example.read").expect("name"),
        version: ContractVersion::new("1").expect("version"),
    };
    let mut r = request(OperationIntent::Invocation {
        contract: contract.clone(),
    });
    r.key = session_key(&r, "read");
    let result = Response::Invoked(InvocationOutcome::Returned(serde_json::Value::Null));
    let event = Event::Extension(ExtensionEvent {
        name: contract.name,
        resource: r.key.resource().clone(),
        payload: serde_json::Value::Null,
    });
    let first = entry(&r, &stream, 1, event);
    reserve(&journal, &r, token).await?;
    journal
        .append_and_settle_operation(&first, &r.key, &r.fingerprint, &result, 100, token)
        .await?;
    assert!(stored(&store, &first).await?);
    let work = journal.pending_work(SESSION, 1, token).await?;
    assert_eq!(work.executions, [] as [raep_ports::PendingExecution; 0]);
    Ok(())
}

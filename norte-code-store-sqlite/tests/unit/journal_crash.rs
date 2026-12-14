//! Process loss *after* a successful journal transaction. No runtime, model,
//! network or transcript is involved; these are not mid-transaction faults.

use super::{Admission, Error, Journal, OperationIntent, OperationReservation, submission};
use crate::SqliteStore;
use raep_ports::{
    DurableSessionJournal, JournalEntry, ObservationCursor, OwnershipLease, PendingSubmission,
};
use raep_types_v2::{
    Envelope, Event, EventPosition, ExecutionAccepted, ExecutionId, ExecutionLifecycle,
    ExecutionObservation, ExecutionObservationPayload, ExecutionOutcome, FrameId, MessageId,
    Response, Sequence, StreamId, StreamPosition,
};
use std::{path::Path, time::Duration};
use tokio::{process::Command, time::timeout};

type Check = Result<(), Box<dyn std::error::Error>>;
const CUT: &str = "NC_SQLITE_JOURNAL_CHILD_CUT";
const EXIT: i32 = 73;
const SESSION: &str = "session";
const DATABASE: &str = "journal.db";
const BASELINE: &str = "before.json";

fn request() -> OperationReservation {
    let mut request = submission("restart");
    if let OperationIntent::Submission { input, .. } = &mut request.intent {
        input.id = MessageId::new("original-input").expect("id");
    }
    request
}

fn observation(
    request: &OperationReservation,
    stream: StreamId,
    execution: &ExecutionId,
    sequence: u64,
    state: ExecutionLifecycle,
) -> JournalEntry {
    let event = Event::Execution(ExecutionObservationPayload {
        execution_id: execution.clone(),
        observation: ExecutionObservation::Lifecycle(state),
    });
    let position = EventPosition {
        session: request.session.clone(),
        position: StreamPosition {
            stream,
            sequence: Sequence::new(sequence).expect("positive"),
        },
        request: None,
    };
    JournalEntry {
        envelope: Envelope::new(FrameId::generate(), 100, position, event),
        operation: Some(request.key.clone()),
        cursor: Some(ObservationCursor::new(format!("opaque:{sequence}")).expect("cursor")),
    }
}

// The parent runs only this test in a separate process with its own fresh cwd.
#[tokio::test]
#[ignore = "subprocess entry point for the journal restart tests"]
async fn journal_child() -> Check {
    let Ok(cut) = std::env::var(CUT) else {
        return Ok(());
    };
    assert!(matches!(cut.as_str(), "reserved" | "committed"));
    let directory = std::env::current_dir()?;
    let name = directory
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("missing test directory")?;
    let suffix = name
        .strip_prefix("nc-journal-")
        .ok_or("wrong test directory")?;
    uuid::Uuid::parse_str(suffix)?;
    assert!(std::fs::read_dir(&directory)?.next().is_none());
    let store = SqliteStore::open(directory.join(DATABASE)).await?;
    let journal = Journal::create(&store, || 10).await?;
    let port: &dyn DurableSessionJournal = &journal;
    let lease = port.acquire(SESSION, "child", 50).await?;
    let token = lease.fencing_token;
    let initial = port.recover(SESSION, 4, 65_536, 4, token).await?;
    assert_eq!(initial.high_water, 0);
    let r = request();
    let execution = ExecutionId::generate();
    let first = observation(
        &r,
        initial.stream,
        &execution,
        1,
        ExecutionLifecycle::Active,
    );
    // Save expected values before admission; the journal never reads this file.
    std::fs::write(BASELINE, serde_json::to_vec(&(&lease, &first))?)?;
    assert_eq!(
        port.reserve_operation(&r, token).await?,
        Admission::Reserved
    );
    if cut == "reserved" {
        std::process::exit(EXIT);
    }
    let accepted = Response::Accepted(ExecutionAccepted { execution });
    port.append_and_settle_operation(
        first,
        &r.key,
        &r.fingerprint,
        &accepted,
        r.now_millis,
        token,
    )
    .await?;
    std::process::exit(EXIT);
}

async fn run_child(directory: &Path, cut: &str) -> Check {
    let (_, module) = module_path!()
        .split_once("::")
        .ok_or("missing test module")?;
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--ignored", "--exact"])
        .arg(format!("{module}::journal_child"))
        .current_dir(directory)
        .env(CUT, cut)
        .kill_on_drop(true)
        .spawn()?;
    let Ok(status) = timeout(Duration::from_secs(30), child.wait()).await else {
        child.kill().await?;
        return Err("journal child exceeded deadline".into());
    };
    assert_eq!(status?.code(), Some(EXIT), "child did not reach {cut}");
    Ok(())
}

async fn reopen(cut: &str) -> Check {
    let directory = std::env::temp_dir().join(format!("nc-journal-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory)?;
    run_child(&directory, cut).await?;
    let (lease, first): (OwnershipLease, JournalEntry) =
        serde_json::from_slice(&std::fs::read(directory.join(BASELINE))?)?;
    assert_eq!(lease.expires_at_millis, 60);
    let store = SqliteStore::open(directory.join(DATABASE)).await?;
    let before = Journal::open(&store, || 59).await?;
    assert_eq!(
        before.acquire(SESSION, "parent", 50).await,
        Err(Error::LeaseHeld)
    );
    drop(before);
    let reopened = Journal::open(&store, || 60).await?;
    let port: &dyn DurableSessionJournal = &reopened;
    let successor = port.acquire(SESSION, "parent", 50).await?;
    let token = successor.fencing_token;
    assert!(token > lease.fencing_token);
    port.release(&lease).await?;
    assert_eq!(
        port.remove(SESSION, lease.fencing_token).await,
        Err(Error::StaleOwner {
            fencing_token: lease.fencing_token
        })
    );
    let recovered = port.recover(SESSION, 4, 65_536, 4, token).await?;
    assert_eq!(&recovered.stream, first.stream());
    if cut == "reserved" {
        verify_reservation(port, token, &recovered).await?;
    } else {
        verify_commit(port, token, &recovered, first).await?;
    }
    port.remove(SESSION, token).await?;
    let fresh = port.recover(SESSION, 4, 65_536, 4, token).await?;
    assert_ne!(fresh.stream, recovered.stream);
    assert_eq!(fresh.high_water, 0);
    assert!(
        fresh.entries.is_empty()
            && fresh.pending_executions.is_empty()
            && fresh.pending_submissions.is_empty()
    );
    port.release(&successor).await?;
    drop(reopened);
    store.connection().close().await?;
    std::fs::remove_dir_all(directory)?;
    Ok(())
}

async fn verify_reservation(
    port: &dyn DurableSessionJournal,
    token: u64,
    recovered: &raep_ports::JournalRecovery,
) -> Check {
    assert_eq!(recovered.high_water, 0);
    assert!(recovered.entries.is_empty() && recovered.pending_executions.is_empty());
    let mut r = request();
    let OperationIntent::Submission { input, negotiated } = r.intent.clone() else {
        return Err("expected submission".into());
    };
    assert_eq!(
        recovered.pending_submissions,
        [PendingSubmission {
            key: r.key.clone(),
            fingerprint: r.fingerprint.clone(),
            negotiated,
            input: *input,
        }]
    );
    r.now_millis = r
        .now_millis
        .checked_add(r.retention_millis)
        .and_then(|deadline| deadline.checked_add(1))
        .expect("fixture expiry fits");
    assert_eq!(
        port.reserve_operation(&r, token).await?,
        Admission::Indeterminate
    );
    r.retry_with_stable_key = true;
    assert_eq!(
        port.reserve_operation(&r, token).await?,
        Admission::Reserved
    );
    assert_eq!(
        port.reserve_operation(&r, token).await?,
        Admission::InFlight
    );
    Ok(())
}

async fn verify_commit(
    port: &dyn DurableSessionJournal,
    token: u64,
    recovered: &raep_ports::JournalRecovery,
    first: JournalEntry,
) -> Check {
    let execution = first
        .envelope
        .message
        .execution()
        .ok_or("missing execution")?
        .clone();
    assert_eq!(recovered.high_water, 1);
    assert_eq!(recovered.entries.as_slice(), std::slice::from_ref(&first));
    assert_eq!(
        recovered.pending_submissions,
        [] as [raep_ports::PendingSubmission; 0]
    );
    let [pending] = recovered.pending_executions.as_slice() else {
        return Err("missing or duplicate execution".into());
    };
    let r = request();
    assert_eq!(pending.execution_id, execution);
    assert_eq!(pending.key, r.key);
    assert_eq!(pending.cursor, first.cursor);
    assert_eq!(pending.last_lifecycle, Some(ExecutionLifecycle::Active));
    assert_eq!(
        port.reserve_operation(&r, token).await?,
        Admission::Replayed {
            outcome: Box::new(Response::Accepted(ExecutionAccepted {
                execution: execution.clone()
            }))
        }
    );
    let last = observation(
        &r,
        recovered.stream.clone(),
        &execution,
        2,
        ExecutionLifecycle::Settled {
            outcome: ExecutionOutcome::Cancelled,
        },
    );
    port.append(last.clone(), token).await?;
    let tail = port.recover(SESSION, 4, 65_536, 4, token).await?;
    assert_eq!(tail.high_water, 2);
    assert_eq!(tail.entries, [first, last]);
    assert!(tail.pending_executions.is_empty() && tail.pending_submissions.is_empty());
    Ok(())
}

#[tokio::test]
async fn process_loss_after_reservation_preserves_prepared_input() -> Check {
    reopen("reserved").await
}

#[tokio::test]
async fn process_loss_after_commit_replays_accepted_execution_and_cursor() -> Check {
    reopen("committed").await
}

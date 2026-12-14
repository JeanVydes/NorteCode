//! A host without external effect reconciliation can inspect unfinished work
//! but cannot hand it back to the server, even after acquiring a fresh fence.
use super::*;

fn blocked() -> Error {
    Error::Backend("session requires reconciliation".into())
}

const LEASE: i64 = 60_000;
const ROWS: &str = "SELECT hex(operation),hex(fingerprint),phase,hex(prepared),hex(outcome),
                  recorded_at,execution,hex(checkpoint) FROM raep_journal_operations ORDER BY operation";

#[tokio::test]
async fn live_and_reacquired_fences_never_reclaim_ambiguous_effects() -> Result<(), Error> {
    let dir = std::env::temp_dir().join(format!("nc-fence-{}", uuid::Uuid::new_v4()));
    let store = SqliteStore::open_for_host(dir.join("db"))
        .await
        .map_err(backend)?;
    let policy = Policy::default();
    let journal = store.initialize_session_journal(policy).await?;
    let lease = journal.acquire(SESSION, "before", LEASE).await?;
    let token = lease.fencing_token;
    let mut r = submission("original");
    r.retry_with_stable_key = true;
    assert_eq!(
        journal.reserve_operation(&r, token).await?,
        Admission::Reserved
    );
    let flight = store.query_text(ROWS).await;
    assert_eq!(
        journal.recover(SESSION, 4, 4096, 2, token).await,
        Err(blocked())
    );
    assert_eq!(
        journal.reserve_operation(&r, token).await?,
        Admission::InFlight
    );
    assert_eq!(store.query_text(ROWS).await, flight);
    let heads = "SELECT resource FROM raep_journal_heads";
    assert_eq!(store.query_text(heads).await.len(), 0);
    journal
        .mark_operation_indeterminate(&r.session, &r.key, &r.fingerprint, token)
        .await?;
    let uncertain = store.query_text(ROWS).await;
    assert_ne!(uncertain, flight);
    let pending = journal.pending_work(SESSION, 1, token).await?;
    assert_eq!(pending.submissions.len(), 1);
    assert_eq!(journal.reserve_operation(&r, token).await, Err(blocked()));
    let mut limited = r.clone();
    limited.allow_effect = false;
    assert_eq!(
        journal.reserve_operation(&limited, token).await?,
        Admission::EffectLimit
    );
    let mut conflict = r.clone();
    conflict.fingerprint = Fingerprint::new([0; 32]);
    assert_eq!(
        journal.reserve_operation(&conflict, token).await?,
        Admission::Conflict
    );
    assert_eq!(store.query_text(ROWS).await, uncertain);

    // Deterministic expiry without sleeping. The lease and its cache are not
    // evidence that an earlier runtime did or did not receive this submission.
    store
        .execute("UPDATE raep_journal_leases SET expires_at=0", vec![])
        .await
        .map_err(backend)?;
    let next = journal
        .acquire(SESSION, "after", LEASE)
        .await?
        .fencing_token;
    assert!(next > token);
    journal.release(&lease).await?;
    assert_eq!(
        journal.remove(SESSION, token).await,
        Err(Error::StaleOwner {
            fencing_token: token
        })
    );
    drop(journal);
    let reopened = store.open_session_journal(policy).await?;
    assert_eq!(
        reopened.recover(SESSION, 4, 4096, 2, next).await,
        Err(blocked())
    );
    assert_eq!(reopened.remove(SESSION, next).await, Err(blocked()));
    r.now_millis = i64::MAX;
    assert_eq!(reopened.reserve_operation(&r, next).await, Err(blocked()));
    assert_eq!(
        reopened.reserve_operation(&submission("fresh"), next).await,
        Err(blocked())
    );
    assert_eq!(reopened.pending_work(SESSION, 1, next).await?, pending);
    assert_eq!(store.query_text(ROWS).await, uncertain);

    let mut other = submission("fresh");
    other.session = SessionId::new("another").expect("session");
    other.key = session_key(&other, "fresh");
    let clean = reopened
        .acquire(other.session.as_str(), "after", LEASE)
        .await?;
    assert_eq!(
        reopened
            .reserve_operation(&other, clean.fencing_token)
            .await?,
        Admission::Reserved
    );
    drop((reopened, store));
    std::fs::remove_dir_all(dir).map_err(backend)?;
    Ok(())
}

#[tokio::test]
async fn winner_can_publish_and_only_a_drained_session_can_retire() -> Result<(), Error> {
    let dir = std::env::temp_dir().join(format!("nc-drain-{}", uuid::Uuid::new_v4()));
    let store = SqliteStore::open_for_host(dir.join("db"))
        .await
        .map_err(backend)?;
    let journal = store.initialize_session_journal(Policy::default()).await?;
    let token = journal.acquire(SESSION, "host", LEASE).await?.fencing_token;
    let read = async || journal.recover(SESSION, 4, 4096, 2, token).await;
    let initial = read().await?;
    let request = submission("winner");
    let other = submission("another");
    assert_eq!(
        journal.reserve_operation(&request, token).await?,
        Admission::Reserved
    );
    assert_eq!(
        journal.reserve_operation(&other, token).await,
        Err(blocked())
    );
    let id = ExecutionId::generate();
    let accepted = Response::Accepted(ExecutionAccepted {
        execution: id.clone(),
    });
    journal
        .settle_operation(
            &request.session,
            &request.key,
            &request.fingerprint,
            &accepted,
            100,
            token,
        )
        .await?;
    let replay = Admission::Replayed {
        outcome: Box::new(accepted),
    };
    assert_eq!(journal.reserve_operation(&request, token).await?, replay);
    assert_eq!(read().await, Err(blocked()));
    assert_eq!(
        journal.reserve_operation(&other, token).await,
        Err(blocked())
    );
    assert_eq!(journal.remove(SESSION, token).await, Err(blocked()));
    let terminal = Phase::Settled {
        outcome: ExecutionOutcome::Cancelled,
    };
    let event = entry(&request, &initial.stream, 1, phase(&id, terminal));
    journal.append(event.clone(), token).await?;
    assert_eq!(read().await?.entries, [event]);
    assert_eq!(journal.reserve_operation(&request, token).await?, replay);
    assert_eq!(
        journal.reserve_operation(&other, token).await?,
        Admission::Reserved
    );
    // A blocked admission after expiry rolls back its staged receipt pruning.
    let mut late = submission("late");
    late.now_millis = 121;
    assert_eq!(
        journal.reserve_operation(&late, token).await,
        Err(blocked())
    );
    assert_eq!(journal.reserve_operation(&request, token).await?, replay);
    let denied = Response::Rejected(ProtocolError::new(
        ErrorCode::Standard(StandardErrorCode::Forbidden),
        "denied",
    ));
    journal
        .settle_operation(
            &other.session,
            &other.key,
            &other.fingerprint,
            &denied,
            100,
            token,
        )
        .await?;
    journal.remove(SESSION, token).await?;
    let clean = read().await?;
    assert_ne!(clean.stream, initial.stream);
    assert_eq!(clean.high_water, 0);
    drop((journal, store));
    std::fs::remove_dir_all(dir).map_err(backend)?;
    Ok(())
}

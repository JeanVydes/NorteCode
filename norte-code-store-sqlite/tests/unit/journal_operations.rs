//! RAEP admission tests use the real `SQLite` writer and native protocol values.

use super::*;
use crate::SqliteStore;
use raep_ports::InteractionDenial;
use raep_types_v2::{
    ApprovalDecision, Content, ContentPart, ContractVersion, ErrorCode, Event, ExecutionAccepted,
    ExecutionId, ExtensionName, InteractionAnswer, InteractionEvent, InteractionId,
    InteractionOpened, InteractionRequest, InvocationId, InvocationOutcome, Message, MessageId,
    Observed, OperationContractId, Principal, ProtocolError, ResourceRef, Response,
    StandardCapability, StandardErrorCode, SubjectId, TenantId,
};

#[path = "journal_append.rs"]
mod append_cases;

#[path = "journal_conformance.rs"]
mod conformance;
#[path = "journal_crash.rs"]
mod crash;

fn key(resource: ResourceRef, tenant: Option<TenantId>) -> OperationKey {
    OperationKey::new(
        Principal {
            subject: SubjectId::new("peer").expect("subject"),
            tenant,
        },
        resource,
        InvocationId::new("call").expect("invocation"),
    )
}

fn request(intent: OperationIntent) -> OperationReservation {
    OperationReservation {
        session: SessionId::new("session").expect("session"),
        key: key(ResourceRef::Server, None),
        fingerprint: Fingerprint::new([9; 32]),
        now_millis: 100,
        retention_millis: 20,
        retry_with_stable_key: false,
        allow_effect: true,
        intent,
    }
}

fn submission(invocation: &str) -> OperationReservation {
    let mut reserved = request(OperationIntent::Submission {
        negotiated: [StandardCapability::ClientTools].into_iter().collect(),
        input: Box::new(Message {
            id: MessageId::generate(),
            content: Content::new(vec![ContentPart::Text("texto".into())]).expect("text"),
        }),
    });
    reserved.key = session_key(&reserved, invocation);
    reserved
}

fn session_key(request: &OperationReservation, id: &str) -> OperationKey {
    OperationKey::new(
        request.key.principal().clone(),
        ResourceRef::Session(request.session.clone()),
        InvocationId::new(id).expect("invocation"),
    )
}

#[tokio::test]
async fn global_conflicts_retry_and_expiry_respect_fences_and_capacity() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.expect("open");
    let journal = Journal::create(&store, || 10).await?;
    let token = journal.acquire("session", "a", 100).await?.fencing_token;
    let admit = async |op: &OperationReservation| journal.reserve_operation(op, token).await;
    let other = journal.acquire("other", "b", 100).await?.fencing_token;
    let mut r = request(OperationIntent::Command);
    let execution = ExecutionId::generate();
    r.key = key(ResourceRef::Execution(execution.clone()), None);
    r.allow_effect = false;
    assert_eq!(admit(&r).await?, Admission::EffectLimit);
    r.allow_effect = true;
    let (a, b) = tokio::join!(admit(&r), admit(&r));
    assert!(matches!(
        (a?, b?),
        (Admission::InFlight, Admission::Reserved) | (Admission::Reserved, Admission::InFlight)
    ));
    let foreign = OperationReservation {
        session: SessionId::new("other").expect("session"),
        ..r.clone()
    };
    assert_eq!(
        journal.reserve_operation(&foreign, other).await?,
        Admission::Conflict
    );
    let mark = async |fence| {
        journal
            .mark_operation_indeterminate((&r).into(), fence)
            .await
    };
    assert!(matches!(mark(other).await, Err(Error::StaleOwner { .. })));
    mark(token).await?;
    r.now_millis = 500;
    assert_eq!(admit(&r).await?, Admission::Indeterminate);
    r.retry_with_stable_key = true;
    r.allow_effect = false;
    assert_eq!(admit(&r).await?, Admission::EffectLimit);
    let bad = OperationReservation {
        fingerprint: Fingerprint::new([0; 32]),
        ..r.clone()
    };
    assert_eq!(admit(&bad).await?, Admission::Conflict);
    r.allow_effect = true;
    assert_eq!(admit(&r).await?, Admission::Reserved);
    assert_eq!(admit(&r).await?, Admission::InFlight);
    let result = Response::CancellationRequested(execution);
    let settle = async |op: &OperationReservation| {
        journal
            .settle_operation(op.into(), &result, 500, token)
            .await
    };
    assert!(settle(&bad).await.is_err());
    settle(&r).await?;
    assert!(
        journal
            .mark_operation_indeterminate((&r).into(), token)
            .await
            .is_err()
    );
    assert!(settle(&r).await.is_err());
    r.now_millis = 520;
    r.allow_effect = false;
    assert_eq!(
        admit(&r).await?,
        Admission::Replayed {
            outcome: Box::new(result)
        }
    );
    r.allow_effect = true;
    r.now_millis = 521;
    assert_eq!(admit(&r).await?, Admission::Reserved);
    for n in 1..=MAX_OPERATIONS {
        r.key = key(
            ResourceRef::Server,
            Some(TenantId::new(n.to_string()).expect("id")),
        );
        let decision = admit(&r).await;
        if n == MAX_OPERATIONS {
            assert_eq!(
                decision,
                Err(Error::Capacity {
                    max: MAX_OPERATIONS
                })
            );
        } else {
            assert_eq!(decision?, Admission::Reserved);
        }
    }
    let tx = journal.fenced("session", token).await?;
    retire(&tx, "session").await?;
    tx.commit().await.map_err(backend)?;
    assert_eq!(
        journal.reserve_operation(&foreign, other).await?,
        Admission::Reserved
    );
    Ok(())
}

#[tokio::test]
async fn pending_limits_precede_payload_reads_and_preserve_admission() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.expect("open");
    let journal = Journal::create(&store, || 10).await?;
    let token = journal.acquire("session", "a", 100).await?.fencing_token;
    let pending = async |max| journal.pending_work("session", max, token).await;
    assert_eq!(pending(0).await?, raep_ports::PendingWork::default());
    let r = submission("pending");
    assert_eq!(
        journal.reserve_operation(&r, token).await?,
        Admission::Reserved
    );
    assert_eq!(pending(0).await, Err(Error::RecoveryLimit { max: 0 }));
    let before = pending(1).await?;
    let OperationIntent::Submission { negotiated, input } = &r.intent else {
        panic!("submission");
    };
    let oversized = i64::try_from(codec::MAX_ROW_BYTES + 1).map_err(backend)?;
    let changed = store
        .execute(
            "UPDATE raep_journal_operations SET prepared = zeroblob(?) WHERE phase = 'flight'",
            vec![oversized.into()],
        )
        .await
        .map_err(backend)?;
    assert_eq!(changed, 1);
    assert_eq!(
        pending(1).await,
        Err(Error::Integrity("oversized pending journal value".into()))
    );
    // Only undo the fixture if the failed read left both phase and payload intact.
    let restored = store
        .execute(
            "UPDATE raep_journal_operations SET prepared = ?
             WHERE phase = 'flight' AND prepared = zeroblob(?)",
            vec![encode(&(negotiated, input))?.into(), oversized.into()],
        )
        .await
        .map_err(backend)?;
    assert_eq!(restored, 1);
    assert_eq!(pending(1).await?, before);
    assert_eq!(
        journal.reserve_operation(&r, token).await?,
        Admission::InFlight
    );
    Ok(())
}

#[tokio::test]
async fn prepared_reopen_staged_rollback_and_standalone_acceptance() -> Result<(), Error> {
    let directory = std::env::temp_dir().join(format!("norte-admission-{}", uuid::Uuid::new_v4()));
    let file = directory.join("sessions.db");
    let mut r = submission("first");
    let token = {
        let store = SqliteStore::open(&file).await.expect("open");
        let journal = Journal::create(&store, || 1).await?;
        let token = journal.acquire("session", "a", 10).await?.fencing_token;
        assert_eq!(
            journal.reserve_operation(&r, token).await?,
            Admission::Reserved
        );
        journal
            .mark_operation_indeterminate((&r).into(), token)
            .await?;
        token
    };
    let store = SqliteStore::open(&file).await.expect("reopen");
    let journal = Journal::open(&store, || 2).await?;
    let head = journal.head("session", token).await?;
    let admit = async |op: &OperationReservation| journal.reserve_operation(op, token).await;
    let before = journal.pending_work("session", 1, token).await?;
    let OperationIntent::Submission { negotiated, input } = &r.intent else {
        panic!("submission");
    };
    assert!(
        matches!(before.submissions.as_slice(), [p] if p.key == r.key
        && p.fingerprint == r.fingerprint && &p.negotiated == negotiated && p.input == **input)
    );
    let response = Response::Accepted(ExecutionAccepted {
        execution: ExecutionId::generate(),
    });
    let tx = journal.fenced("session", token).await?;
    receipt::stage(&tx, (&r).into(), &response, 100).await?;
    tx.rollback().await.map_err(backend)?;
    assert_eq!(journal.pending_work("session", 1, token).await?, before);
    assert_eq!(admit(&r).await?, Admission::Indeterminate);
    let second = submission("second");
    assert_eq!(admit(&second).await?, Admission::Reserved);
    assert_eq!(
        journal.pending_work("session", 1, token).await,
        Err(Error::RecoveryLimit { max: 1 })
    );
    journal
        .settle_operation((&r).into(), &response, 100, token)
        .await?;
    assert!(matches!(
        journal
            .settle_operation((&second).into(), &response, 100, token)
            .await,
        Err(Error::Integrity(_))
    ));
    let after = journal.pending_work("session", 1, token).await?;
    assert!(matches!(after.executions.as_slice(), [p] if p.key == r.key && p.cursor.is_none()));
    assert!(matches!(after.submissions.as_slice(), [p] if p.key == second.key));
    assert_eq!(journal.head("session", token).await?, head);
    r.now_millis = i64::MAX;
    assert_eq!(
        admit(&r).await?,
        Admission::Replayed {
            outcome: Box::new(response)
        }
    );
    let rejected = Response::Rejected(ProtocolError::new(
        ErrorCode::Standard(StandardErrorCode::Forbidden),
        "denied",
    ));
    journal
        .settle_operation((&second).into(), &rejected, 100, token)
        .await?;
    assert_eq!(
        journal.pending_work("session", 1, token).await?.submissions,
        [] as [raep_ports::PendingSubmission; 0]
    );
    drop((journal, store));
    let _ = std::fs::remove_dir_all(directory);
    Ok(())
}

#[tokio::test]
async fn invocation_keeps_its_contract_and_interactions_cannot_be_reclaimed() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.expect("open");
    let journal = Journal::create(&store, || 10).await?;
    let token = journal.acquire("session", "a", 100).await?.fencing_token;
    let admit = async |op: &OperationReservation| journal.reserve_operation(op, token).await;
    let contract = OperationContractId {
        name: ExtensionName::new("example.run").expect("name"),
        version: ContractVersion::new("2").expect("version"),
    };
    let r = request(OperationIntent::Invocation {
        contract: contract.clone(),
    });
    assert_eq!(admit(&r).await?, Admission::Reserved);
    let execution = ExecutionId::generate();
    let outcome = Response::Invoked(InvocationOutcome::Started(execution.clone()));
    journal
        .settle_operation((&r).into(), &outcome, 100, token)
        .await?;
    let work = journal.pending_work("session", 1, token).await?;
    assert!(matches!(work.executions.as_slice(), [p] if p.contract.as_ref() == Some(&contract)));
    let id = InteractionId::generate();
    let mut reply = request(OperationIntent::RespondInteraction {
        interaction: id.clone(),
        answer: Box::new(InteractionAnswer::Approval(ApprovalDecision::Deny)),
    });
    reply.key = session_key(&reply, "answer");
    assert_eq!(
        admit(&reply).await?,
        Admission::InteractionDenied(InteractionDenial::NotFound)
    );
    let tx = journal.fenced("session", token).await?;
    let mut ledger = InteractionLedger::default();
    ledger.observe(
        &Event::Interaction(Observed {
            execution,
            value: InteractionEvent::Opened(InteractionOpened {
                id: id.clone(),
                expires_at_ms: 200,
                request: InteractionRequest::Approval("fixture".into()),
            }),
        }),
        MAX_OPERATIONS,
    )?;
    save_challenges(&tx, "session", &ledger).await?;
    tx.commit().await.map_err(backend)?;
    assert_eq!(admit(&reply).await?, Admission::Reserved);
    journal
        .mark_operation_indeterminate((&reply).into(), token)
        .await?;
    reply.retry_with_stable_key = true;
    assert_eq!(admit(&reply).await?, Admission::Indeterminate);
    let received = Response::InteractionReceived(id);
    journal
        .settle_operation((&reply).into(), &received, 101, token)
        .await?;
    reply.key = session_key(&reply, "answer-again");
    assert_eq!(
        admit(&reply).await?,
        Admission::InteractionDenied(InteractionDenial::Conflict)
    );
    Ok(())
}

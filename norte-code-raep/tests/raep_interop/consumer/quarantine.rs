//! A prepared submission is not permission to repeat a host effect. Exercise
//! both the server's still-cached retry path and the reload after a lost fence.
use super::super::{TOKEN, adapter, fixture, host};
use super::{
    Binding, Connection, Endpoint, PROMPT, Result, answer, attach_existing, connect, request,
};
use chrono::Utc;
use norte_code_core::directory::{RequestLedger, SessionDirectory};
use norte_code_store_sqlite::SqliteStore;
use norte_testing::ScriptedModel;
use raep_ports::{
    DurableAdmission, DurableSessionJournal, DurableStorageError, OperationIntent,
    OperationReservation, PendingSubmission, RuntimeError,
};
use raep_types_v2::{
    AttachAccess, AttachRequest, Content, ContentPart, ErrorCode, InvocationId, Message, MessageId,
    Request, ResourceRef, Response, SessionId, SessionTarget, StandardErrorCode as Code,
    SubmitRequest,
};
use std::{net::Ipv4Addr, path::Path, sync::Arc, time::Duration};
use tokio::{
    net::TcpListener,
    sync::{mpsc, oneshot},
    time::{sleep, timeout},
};

#[tokio::test]
async fn uncertain_submit_cannot_be_reclaimed_by_retry_or_observe() -> Result<()> {
    let root = std::env::temp_dir().join(format!("nc-raep-quarantine-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root)?;
    timeout(Duration::from_secs(20), Box::pin(exercise(&root))).await??;
    std::fs::remove_dir_all(root)?;
    Ok(())
}

async fn exercise(root: &Path) -> Result<()> {
    let store = Arc::new(SqliteStore::open_for_host(root.join("sessions.db")).await?);
    let journal = store.initialize_session_journal(adapter::JOURNAL).await?;
    let model = Arc::new(ScriptedModel::new(norte_testing::model("test/scripted")));
    let (runtime, config) =
        host(store.clone(), store.clone(), store.clone(), model.clone()).await?;
    let uploads = Arc::new(store.uploads());
    let session = fixture::provision(&runtime, &config, uploads.as_ref(), TOKEN).await?;
    let before = store.sessions().await?;
    assert_eq!(before.len(), 1);
    assert!(!store.session_journal_requires_reconciliation().await?);

    // Count entry into the actual ExecutionControl port. Counting only model
    // calls would miss an unsafe reconciliation stopped by host idempotency.
    let (called, mut calls) = mpsc::channel(8);
    let cut: adapter::BeforeSubmit = Arc::new(move |ctx, input| {
        called
            .try_send(PendingSubmission {
                key: ctx.key().clone(),
                fingerprint: ctx.fingerprint().clone(),
                negotiated: ctx.negotiated().clone(),
                input: input.clone(),
            })
            .expect("test owns the receiver");
        Err(RuntimeError::OutcomeUnknown {
            message: "test interruption".into(),
        })
    });
    let router = adapter::router(&runtime, config, uploads, Some(journal.clone()), Some(cut))?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let endpoint = Endpoint::new(&format!("http://{}", listener.local_addr()?), TOKEN)?;
    let (stop, stopped) = oneshot::channel();
    let server = axum::serve(listener, router).with_graceful_shutdown(async move {
        let _ = stopped.await;
    });
    let exchange = async {
        let result = exercise_client(&endpoint, &session, journal.as_ref(), &mut calls).await;
        let _ = stop.send(());
        result
    };
    let (network, result) = tokio::join!(server.into_future(), Box::pin(exchange));
    network?;
    result?;
    runtime.service.shutdown().await?;
    assert!(calls.try_recv().is_err());
    assert_eq!(store.sessions().await?, before);
    assert_eq!(store.requests(None).await?.len(), 0);
    assert_eq!(model.request_count(), 0);
    assert!(store.session_journal_requires_reconciliation().await?);
    Ok(())
}

async fn rejected(client: &mut Connection, command: Request, expected: Code) -> Result<()> {
    let id = client.send(request(command)).await?;
    let item = client
        .receive_selectable()
        .await?
        .ok_or("missing refusal")?;
    let Response::Rejected(error) = answer(item, &id)? else {
        return Err("expected a correlated refusal".into());
    };
    assert_eq!(error.code, ErrorCode::Standard(expected));
    Ok(())
}

async fn exercise_client(
    endpoint: &Endpoint,
    session: &SessionId,
    journal: &dyn DurableSessionJournal,
    calls: &mut mpsc::Receiver<PendingSubmission>,
) -> Result<()> {
    let mut owner = connect(endpoint, Binding::HttpSse).await?;
    let mut observer = connect(endpoint, Binding::HttpSse).await?;
    let binding = attach_existing(&mut owner, session).await?;
    let submit = SubmitRequest {
        attachment: binding.attachment,
        invocation: InvocationId::generate(),
        message: Message {
            id: MessageId::generate(),
            content: Content::new(vec![ContentPart::Text(PROMPT.into())])?,
        },
    };
    let exact = Request::Submit(submit.clone());
    rejected(&mut owner, exact.clone(), Code::Indeterminate).await?;
    let expected = calls.try_recv()?;
    assert_eq!(
        expected.key.resource(),
        &ResourceRef::Session(session.clone())
    );
    assert!(expected.key.principal().tenant.is_none());
    assert_eq!(expected.key.invocation(), &submit.invocation);
    assert_eq!(expected.input, submit.message);
    assert_eq!(expected.negotiated, owner.handshake().welcome.capabilities);
    assert_eq!(
        expected.fingerprint,
        raep_server::idempotency::request_fingerprint(&exact, &expected.key)
            .map_err(|_| "invalid submission fingerprint")?
    );

    // No restart or expired lease: the live session still has the original
    // submission in memory. Even an observing attach would try to reclaim it.
    let observe = || {
        Request::Attach(AttachRequest {
            target: SessionTarget::Existing(session.clone()),
            access: AttachAccess::Observe,
            invocation: InvocationId::generate(),
            after: None,
        })
    };
    rejected(&mut owner, exact, Code::BackendFailure).await?;
    let another = SubmitRequest {
        invocation: InvocationId::generate(),
        ..submit
    };
    rejected(&mut owner, Request::Submit(another), Code::BackendFailure).await?;
    rejected(&mut observer, observe(), Code::BackendFailure).await?;
    assert!(observer.attachment().is_none());
    assert!(matches!(
        calls.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    owner.shutdown().await?;

    // Obtain an actual successor generation, rather than assuming a sleep
    // expired the previous lease. Nothing has to be injected into the server.
    inspect(journal, session, &expected).await?;
    rejected(&mut observer, observe(), Code::Indeterminate).await?;
    rejected(&mut observer, observe(), Code::BackendFailure).await?;
    assert!(observer.attachment().is_none());
    observer.shutdown().await?;
    inspect(journal, session, &expected).await
}

async fn inspect(
    journal: &dyn DurableSessionJournal,
    session: &SessionId,
    expected: &PendingSubmission,
) -> Result<()> {
    let lease = loop {
        match journal.acquire(session.as_str(), "diagnostics", 5000).await {
            Err(DurableStorageError::LeaseHeld) => sleep(Duration::from_millis(25)).await,
            result => break result?,
        }
    };
    let work = journal
        .pending_work(
            session.as_str(),
            adapter::JOURNAL.operations,
            lease.fencing_token,
        )
        .await?;
    assert_eq!(work.submissions.as_slice(), std::slice::from_ref(expected));
    assert_eq!(work.executions.len(), 0);

    // A non-retrying lookup, with no effect capacity, distinguishes unchanged
    // uncertainty from accidentally granting a new in-flight reservation.
    let lookup = OperationReservation {
        session: session.clone(),
        key: expected.key.clone(),
        fingerprint: expected.fingerprint.clone(),
        intent: OperationIntent::Submission {
            input: Box::new(expected.input.clone()),
            negotiated: expected.negotiated.clone(),
        },
        allow_effect: false,
        retry_with_stable_key: false,
        now_millis: Utc::now().timestamp_millis(),
        retention_millis: adapter::JOURNAL.receipt_retention.as_millis().try_into()?,
    };
    assert_eq!(
        journal
            .reserve_operation(&lookup, lease.fencing_token)
            .await?,
        DurableAdmission::Indeterminate
    );
    journal.release(&lease).await?;
    Ok(())
}

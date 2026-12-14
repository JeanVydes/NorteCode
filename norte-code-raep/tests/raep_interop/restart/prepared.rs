//! A real WebSocket submission dies after protocol admission, before the
//! Service can write an input receipt. No second server may expose attach.
use super::*;
use norte_code_core::directory::RequestLedger;
use raep_ports::PendingSubmission;
use raep_types_v2::{ContentPart, ResourceRef};

pub(super) const STAGE: &str = "prepared";
const ADMITTED: i32 = 76;
const ORACLE: &str = "admission.json";

pub(super) fn cut(model: Arc<ScriptedModel>, directory: &Path) -> adapter::BeforeSubmit {
    let file = directory.join(ORACLE);
    Arc::new(move |ctx, input| {
        assert_eq!(model.request_count(), 0);
        let witness = PendingSubmission {
            key: ctx.key().clone(),
            fingerprint: ctx.fingerprint().clone(),
            negotiated: ctx.negotiated().clone(),
            input: input.clone(),
        };
        // Only the parent reads this oracle. No shutdown or lease release.
        let bytes = serde_json::to_vec(&witness).expect("admission witness");
        std::fs::write(&file, bytes).expect("record admission");
        std::process::exit(ADMITTED);
    })
}

#[tokio::test]
async fn restart_refuses_prepared_submission_before_binding() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("nc-raep-restart-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir)?;
    timeout(Duration::from_secs(30), exercise(&dir))
        .await
        .map_err(|_| "prepared restart exceeded deadline")??;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

async fn exercise(directory: &Path) -> Result<()> {
    let mut first = Server::start(directory, STAGE).await?;
    let origin = first.endpoint()?;
    let exchange =
        consumer::round_trip(&origin, consumer::Binding::WebSocket, &first.session).await;
    assert!(exchange.is_err(), "server replied after the crash point");
    assert_eq!(first.child.wait().await?.code(), Some(ADMITTED));
    let expected: PendingSubmission =
        serde_json::from_slice(&std::fs::read(directory.join(ORACLE))?)?;
    assert_eq!(
        expected.key.resource(),
        &ResourceRef::Session(first.session.clone())
    );
    assert_eq!(
        expected.input.content.as_slice(),
        &[ContentPart::Text(consumer::PROMPT.into())]
    );

    // Same second-stage process as the terminal replay case. It must exit
    // through the outstanding-work barrier, not a lease error or timeout.
    let mut second = Server::spawn(directory, SECOND)?;
    assert_eq!(second.wait().await?.code(), Some(RECONCILE));
    assert!(!directory.join(format!("{SECOND}.ready")).try_exists()?);

    // Only this independent diagnostic reader acquires a lease. It never
    // calls recover, which would convert in-flight rows to uncertain.
    Server::wait_out_lease(adapter::CUT_LEASE).await?;
    let store = SqliteStore::open_for_host(directory.join(DB)).await?;
    let journal = store.open_session_journal(adapter::JOURNAL).await?;
    assert!(store.session_journal_requires_reconciliation().await?);
    let rows = store.sessions().await?;
    let [row] = rows.as_slice() else {
        return Err("missing original session".into());
    };
    assert_eq!(row.key, first.session.as_str());
    let stats = row.stats.as_ref().ok_or("missing session stats")?;
    assert!(stats.input_receipts.is_empty());
    assert_eq!(stats.turn_boundaries.len(), 0);
    assert_eq!(stats.pending_terminal_turn, None);
    assert_eq!(store.requests(None).await?.len(), 0);
    let lease = journal.acquire(&row.key, "diagnostics", 5000).await?;
    let pending = journal
        .pending_work(&row.key, adapter::JOURNAL.operations, lease.fencing_token)
        .await?;
    assert_eq!(pending.submissions, [expected]);
    assert_eq!(pending.executions.len(), 0);
    journal.release(&lease).await?;
    Ok(())
}

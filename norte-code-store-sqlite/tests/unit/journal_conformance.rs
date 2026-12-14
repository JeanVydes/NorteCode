//! The upstream black-box suite runs against a disposable on-disk database.
//! It exercises the port contract, not process loss or runtime idempotency.
use super::Journal;
use crate::SqliteStore;
use raep_conformance::storage::run_storage_conformance;

#[tokio::test]
async fn sqlite_passes_upstream_storage_conformance() -> Result<(), Box<dyn std::error::Error>> {
    let directory =
        std::env::temp_dir().join(format!("norte-conformance-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory)?;
    {
        let store = SqliteStore::open(directory.join("journal.db")).await?;
        let policy = crate::SessionJournalPolicy {
            receipt_retention: std::time::Duration::from_secs(1),
            ..crate::SessionJournalPolicy::default()
        };
        let journal = Journal::create_with(&store, || 10, policy).await?;
        run_storage_conformance(&journal, "nc-sqlite").await?;
        drop(journal);
        store.connection().close().await?;
    }
    // Preserve a failed fixture for inspection. Only retire this test's own directory.
    std::fs::remove_dir_all(directory)?;
    Ok(())
}

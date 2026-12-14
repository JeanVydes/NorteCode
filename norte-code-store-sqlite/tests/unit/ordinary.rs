//! Ordinary startup against disposable databases only.
use super::*;

#[tokio::test]
async fn ordinary_host_accepts_new_and_legacy_stores_but_not_dedicated_journals() -> Check {
    let root = fixture_directory()?;
    let path = root.join("sessions.db");
    let policy = crate::SessionJournalPolicy::default();
    let ordinary = SqliteStore::open_for_unjournaled_host(&path).await?;
    assert_busy(SqliteStore::open_for_host(&path).await);
    assert!(ordinary.initialize_session_journal(policy).await.is_err());
    ordinary
        .db()
        .execute_unprepared("DROP TABLE settings")
        .await?;
    drop(ordinary);
    let legacy = SqliteStore::open_for_unjournaled_host(&path).await?;
    legacy
        .db()
        .execute_unprepared("INSERT INTO settings VALUES('other', 'preserved')")
        .await?;
    drop(legacy);
    let host = SqliteStore::open_for_host(&path).await?;
    drop(host.initialize_session_journal(policy).await?);
    drop(host);
    assert!(SqliteStore::open_for_unjournaled_host(&path).await.is_err());
    let reopened = SqliteStore::reopen_for_host(&path).await?;
    drop(reopened.open_session_journal(policy).await?);
    assert_one_row(
        &reopened
            .query_text("SELECT value FROM settings WHERE key='other'")
            .await,
        &["preserved"],
    );
    drop(reopened);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[tokio::test]
async fn ordinary_rejection_precedes_schema_repair_even_with_partial_evidence() -> Check {
    let root = fixture_directory()?;
    for (i, evidence) in [
        "INSERT INTO settings VALUES('norte-code.raep.session-journal', 'unknown')",
        "DROP TABLE settings; CREATE TABLE RAEP_JOURNAL_orphan(id INTEGER)",
        "ALTER TABLE settings RENAME COLUMN key TO missing",
    ]
    .into_iter()
    .enumerate()
    {
        let path = root.join(format!("{i}.db"));
        let store = SqliteStore::open_for_host(&path).await?;
        store.db().execute_unprepared(evidence).await?;
        store
            .db()
            .execute_unprepared("DROP VIEW pending_steer_blobs")
            .await?;
        drop(store);
        assert!(SqliteStore::open_for_unjournaled_host(&path).await.is_err());
        let untouched = inspect(&path).await?;
        assert_eq!(
            untouched
                .query_text("SELECT name FROM main.sqlite_schema WHERE name='pending_steer_blobs'")
                .await,
            Vec::<Vec<String>>::new()
        );
    }
    fs::remove_dir_all(root)?;
    Ok(())
}

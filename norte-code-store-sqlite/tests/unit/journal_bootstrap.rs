use super::*;

#[tokio::test]
async fn creation_is_explicit_and_released_fences_survive_reopen() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.map_err(backend)?;
    assert!(matches!(
        Journal::open(&store, || 10).await,
        Err(Error::Integrity(_))
    ));
    let first = Journal::create(&store, || 10).await?;
    let before = first.acquire("s", "owner", 10).await?;
    first.release(&before).await?;
    drop(first);
    assert!(matches!(
        Journal::create(&store, || 10).await,
        Err(Error::Integrity(_))
    ));
    let second = Journal::open(&store, || 10).await?;
    let after = second.acquire("s", "owner", 10).await?;
    assert!(after.fencing_token > before.fencing_token);
    assert!(matches!(
        second.head("s", before.fencing_token).await,
        Err(Error::StaleOwner { .. })
    ));
    second.release(&after).await?;
    drop(second);
    store
        .execute("DELETE FROM raep_journal_generation", vec![])
        .await
        .map_err(backend)?;
    refuse_both(&store).await;
    let generations = store
        .query_text("SELECT singleton FROM raep_journal_generation")
        .await;
    assert_eq!(generations, Vec::<Vec<String>>::new());
    Ok(())
}

async fn refuse_both(store: &SqliteStore) {
    assert!(matches!(
        Journal::open(store, || 11).await,
        Err(Error::Integrity(_))
    ));
    assert!(matches!(
        Journal::create(store, || 11).await,
        Err(Error::Integrity(_))
    ));
}

#[tokio::test]
async fn incomplete_or_incompatible_namespaces_are_never_repaired() -> Result<(), Error> {
    for fault in [
        "DROP TABLE raep_journal_entries",
        "DROP INDEX raep_journal_pending",
        "DROP TABLE raep_journal_format",
        "DELETE FROM raep_journal_format",
        "UPDATE raep_journal_format SET version = 999",
        "UPDATE raep_journal_format SET recovery_mode = 1",
        "UPDATE raep_journal_format SET retention_millis = 1",
        "DELETE FROM main.settings",
        "UPDATE main.settings SET value = 'invalid'",
        "UPDATE main.settings SET value = zeroblob(524288)",
        "UPDATE raep_journal_generation SET last_fence = zeroblob(8)",
        "ALTER TABLE raep_journal_operations ADD COLUMN unexpected TEXT",
        "CREATE TEMP TABLE raep_journal_heads (resource TEXT)",
    ] {
        let store = SqliteStore::in_memory().await.map_err(backend)?;
        let journal = Journal::create(&store, || 10).await?;
        journal.acquire("s", "owner", 10).await?;
        drop(journal);
        store.execute(fault, vec![]).await.map_err(backend)?;
        let schema = "SELECT name, sql FROM main.sqlite_schema ORDER BY name";
        let counter = "SELECT hex(last_fence) FROM raep_journal_generation";
        let before = store.query_text(schema).await;
        let version = "SELECT version FROM raep_journal_format";
        let metadata = if fault.contains("DROP TABLE raep_journal_format") {
            None
        } else {
            Some(store.query_text(version).await)
        };
        let generation = store.query_text(counter).await;
        let marker = "SELECT key, typeof(value), length(value) FROM main.settings";
        let settings = store.query_text(marker).await;
        refuse_both(&store).await;
        assert_eq!(store.query_text(schema).await, before);
        assert_eq!(store.query_text(counter).await, generation);
        assert_eq!(store.query_text(marker).await, settings);
        if let Some(metadata) = metadata {
            assert_eq!(store.query_text(version).await, metadata);
        }
    }
    Ok(())
}

#[tokio::test]
async fn partial_fresh_namespace_has_no_bootstrap_authority() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.map_err(backend)?;
    store
        .execute("CREATE VIEW RAEP_JOURNAL_unknown AS SELECT 1", vec![])
        .await
        .map_err(backend)?;
    let schema = "SELECT name, sql FROM main.sqlite_schema ORDER BY name";
    let before = store.query_text(schema).await;
    refuse_both(&store).await;
    assert_eq!(store.query_text(schema).await, before);
    Ok(())
}

#[tokio::test]
async fn prior_formats_are_not_silently_upgraded_at_startup() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.map_err(backend)?;
    drop(Journal::create(&store, || 10).await?);
    let metadata = "SELECT key, value, version FROM main.settings CROSS JOIN raep_journal_format";
    let schema = "SELECT name, sql FROM main.sqlite_schema ORDER BY name";
    for prior in [
        "ALTER TABLE raep_journal_format DROP COLUMN recovery_mode;
         UPDATE raep_journal_format SET version = 4;
         UPDATE main.settings SET value = '4';",
        "DROP INDEX raep_journal_unresolved;
         UPDATE raep_journal_format SET version = 3;
         UPDATE main.settings SET value = '3';",
    ] {
        store
            .db()
            .execute_unprepared(prior)
            .await
            .map_err(backend)?;
        let before = store.query_text(metadata).await;
        let layout = store.query_text(schema).await;
        refuse_both(&store).await;
        assert_eq!(store.query_text(metadata).await, before);
        assert_eq!(store.query_text(schema).await, layout);
    }
    Ok(())
}

#[tokio::test]
async fn host_profile_cannot_be_downgraded_by_one_open_or_one_marker() -> Result<(), Error> {
    let dir = std::env::temp_dir().join(format!("nc-profile-{}", uuid::Uuid::new_v4()));
    let store = SqliteStore::open_for_host(dir.join("db"))
        .await
        .map_err(backend)?;
    let policy = Policy::default();
    drop(store.initialize_session_journal(policy).await?);
    let metadata =
        "SELECT key,value,recovery_mode FROM main.settings CROSS JOIN raep_journal_format";
    let before = store.query_text(metadata).await;
    refuse_both(&store).await;
    assert_eq!(store.query_text(metadata).await, before);
    drop(store.open_session_journal(policy).await?);
    store
        .execute("UPDATE raep_journal_format SET recovery_mode=2", vec![])
        .await
        .map_err(backend)?;
    refuse_both(&store).await;
    assert!(matches!(
        store.open_session_journal(policy).await,
        Err(Error::Integrity(_))
    ));
    store
        .execute("UPDATE raep_journal_format SET recovery_mode=1", vec![])
        .await
        .map_err(backend)?;
    store
        .execute(
            "UPDATE main.settings SET value=? WHERE key=?",
            vec![marker(RecoveryMode::Contract).into(), MARKER.into()],
        )
        .await
        .map_err(backend)?;
    refuse_both(&store).await;
    assert!(matches!(
        store.open_session_journal(policy).await,
        Err(Error::Integrity(_))
    ));
    drop(store);
    std::fs::remove_dir_all(dir).map_err(backend)?;
    Ok(())
}

#[tokio::test]
async fn marker_failure_rolls_back_schema_allocator_and_profile() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.map_err(backend)?;
    store
        .execute(
            "INSERT INTO main.settings VALUES ('unrelated', 'keep')",
            vec![],
        )
        .await
        .map_err(backend)?;
    store
        .execute(
            "CREATE TRIGGER reject_marker BEFORE INSERT ON main.settings
         BEGIN SELECT RAISE(ABORT, 'fixture'); END",
            vec![],
        )
        .await
        .map_err(backend)?;
    let schema = "SELECT name, sql FROM main.sqlite_schema ORDER BY name";
    let settings = "SELECT key, value FROM main.settings ORDER BY key";
    let before = store.query_text(schema).await;
    let unrelated = store.query_text(settings).await;
    assert!(matches!(
        Journal::create(&store, || 10).await,
        Err(Error::Backend(_))
    ));
    assert_eq!(store.query_text(schema).await, before);
    assert_eq!(store.query_text(settings).await, unrelated);
    store
        .execute("DROP TRIGGER reject_marker", vec![])
        .await
        .map_err(backend)?;
    let journal = Journal::create(&store, || 10).await?;
    assert_eq!(journal.acquire("s", "owner", 10).await?.fencing_token, 1);
    assert!(
        store
            .query_text(settings)
            .await
            .contains(unrelated.first().expect("sentinel"))
    );
    Ok(())
}

#[tokio::test]
async fn marker_survives_loss_of_the_entire_journal_namespace() -> Result<(), Error> {
    let store = SqliteStore::in_memory().await.map_err(backend)?;
    let journal = Journal::create(&store, || 10).await?;
    journal.acquire("s", "owner", 10).await?;
    drop(journal);
    store
        .db()
        .execute_unprepared(
            "DROP TABLE raep_journal_entries;
         DROP TABLE raep_journal_retention;
         DROP TABLE raep_journal_heads;
         DROP TABLE raep_journal_interactions;
         DROP TABLE raep_journal_operations;
         DROP TABLE raep_journal_leases;
         DROP TABLE raep_journal_generation;
         DROP TABLE raep_journal_format;",
        )
        .await
        .map_err(backend)?;
    let schema = "SELECT name FROM main.sqlite_schema WHERE name GLOB 'raep_journal_*'";
    let settings = "SELECT key, value FROM main.settings ORDER BY key";
    assert_eq!(store.query_text(schema).await.len(), 0);
    let before = store.query_text(settings).await;
    assert!(
        before
            .iter()
            .any(|row| row.starts_with(&[MARKER.to_owned(), marker(RecoveryMode::Contract)]))
    );
    refuse_both(&store).await;
    assert_eq!(store.query_text(schema).await.len(), 0);
    assert_eq!(store.query_text(settings).await, before);
    Ok(())
}

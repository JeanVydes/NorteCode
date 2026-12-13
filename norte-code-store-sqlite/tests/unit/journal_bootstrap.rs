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
        refuse_both(&store).await;
        assert_eq!(store.query_text(schema).await, before);
        assert_eq!(store.query_text(counter).await, generation);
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

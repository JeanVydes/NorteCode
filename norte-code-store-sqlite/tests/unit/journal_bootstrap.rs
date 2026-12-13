//! Explicit create versus reopen for the disposable RAEP journal fixture.
//! A missing allocator cannot be reconstructed from leases: released tokens
//! must stay fenced even when the lease table is empty.
use super::{
    ConnectionTrait, DatabaseTransaction, Error, Journal, Policy, SqliteStore, backend, sql,
    unsigned,
};

const FORMAT: i64 = 2;
const SCHEMA: [&str; 4] = [
    include_str!("../../src/journal/schema.sql"),
    include_str!("journal_operations.sql"),
    include_str!("journal_append.sql"),
    "CREATE TABLE raep_journal_format (
        singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
        version INTEGER NOT NULL,
        value_bytes INTEGER NOT NULL, events INTEGER NOT NULL, replay_bytes INTEGER NOT NULL,
        operations INTEGER NOT NULL, pending_items INTEGER NOT NULL, pending_bytes INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE raep_journal_retention (
        resource TEXT PRIMARY KEY REFERENCES raep_journal_heads(resource) ON DELETE CASCADE,
        entries INTEGER NOT NULL CHECK(entries > 0),
        bytes INTEGER NOT NULL CHECK(bytes > 0)
    ) STRICT;",
];

enum Access {
    Create,
    Reopen,
}

fn invalid() -> Error {
    Error::Integrity("incomplete or incompatible journal namespace".into())
}

impl<F: Fn() -> i64 + Sync> Journal<F> {
    pub(super) async fn create(store: &SqliteStore, now_millis: F) -> Result<Self, Error> {
        Self::create_with(store, now_millis, Policy::default()).await
    }

    pub(super) async fn open(store: &SqliteStore, now_millis: F) -> Result<Self, Error> {
        Self::open_with(store, now_millis, Policy::default()).await
    }

    pub(super) async fn create_with(
        store: &SqliteStore,
        now_millis: F,
        policy: Policy,
    ) -> Result<Self, Error> {
        Self::bootstrap(store, now_millis, policy, Access::Create).await
    }

    pub(super) async fn open_with(
        store: &SqliteStore,
        now_millis: F,
        policy: Policy,
    ) -> Result<Self, Error> {
        Self::bootstrap(store, now_millis, policy, Access::Reopen).await
    }

    async fn bootstrap(
        store: &SqliteStore,
        now_millis: F,
        policy: Policy,
        access: Access,
    ) -> Result<Self, Error> {
        let values = policy.parameters()?;
        let journal = Self {
            policy,
            db: store.connection(),
            now_millis,
        };
        let tx = journal.writer().await?;
        let expected = layout();
        if matches!(access, Access::Create) {
            if !inventory(&tx, 1).await?.is_empty() {
                return Err(invalid());
            }
            for ddl in SCHEMA {
                tx.execute_unprepared(ddl).await.map_err(backend)?;
            }
            tx.execute_raw(sql(
                "INSERT INTO raep_journal_format(singleton, version, value_bytes, events, replay_bytes,
                 operations, pending_items, pending_bytes) VALUES(1, ?, ?, ?, ?, ?, ?, ?)",
                std::iter::once(FORMAT).chain(values).map(Into::into),
            ))
            .await
            .map_err(backend)?;
        }
        let limit = expected.len().checked_add(1).ok_or_else(invalid)?;
        if inventory(&tx, limit).await? != expected {
            return Err(invalid());
        }
        validate_allocator(&tx, values).await?;
        tx.commit().await.map_err(backend)?;
        Ok(journal)
    }
}

// Compare the fixture's complete, static CREATE statements, not just names.
// SQLite omits IF NOT EXISTS and the terminating semicolon in sqlite_schema.
fn layout() -> Vec<String> {
    let mut objects: Vec<_> = SCHEMA
        .iter()
        .flat_map(|source| source.split(';'))
        .filter_map(|statement| statement.split_once("CREATE "))
        .map(|(_, body)| {
            format!("CREATE {body}")
                .replace(" IF NOT EXISTS", "")
                .replace("\r\n", "\n")
        })
        .collect();
    objects.sort_unstable();
    objects
}

async fn inventory(tx: &DatabaseTransaction, limit: usize) -> Result<Vec<String>, Error> {
    // Nothing in temp may shadow the unqualified fixture queries. Include
    // named indexes or triggers on these tables even with unrelated names.
    let rows = tx
        .query_all_raw(sql(
            "SELECT sql FROM main.sqlite_schema WHERE sql IS NOT NULL
         AND (lower(name) GLOB 'raep_journal_*' OR lower(tbl_name) GLOB 'raep_journal_*')
         UNION ALL
         SELECT '' FROM temp.sqlite_schema WHERE lower(name) GLOB 'raep_journal_*'
             OR lower(tbl_name) GLOB 'raep_journal_*' LIMIT ?",
            [i64::try_from(limit).map_err(backend)?.into()],
        ))
        .await
        .map_err(backend)?;
    let mut objects = Vec::with_capacity(rows.len());
    for row in rows {
        objects.push(
            row.try_get::<String>("", "sql")
                .map_err(backend)?
                .replace("\r\n", "\n"),
        );
    }
    objects.sort_unstable();
    Ok(objects)
}

async fn validate_allocator(tx: &DatabaseTransaction, values: [i64; 6]) -> Result<(), Error> {
    let row = tx
        .query_one_raw(sql(
            "SELECT g.last_fence FROM raep_journal_generation g
         JOIN raep_journal_format f ON f.singleton = g.singleton
         WHERE g.singleton = 1 AND f.version = ?
           AND f.value_bytes = ? AND f.events = ? AND f.replay_bytes = ?
           AND f.operations = ? AND f.pending_items = ? AND f.pending_bytes = ?
           AND NOT EXISTS (SELECT 1 FROM raep_journal_leases WHERE fence > g.last_fence)",
            std::iter::once(FORMAT).chain(values).map(Into::into),
        ))
        .await
        .map_err(backend)?
        .ok_or_else(invalid)?;
    unsigned(&row, "last_fence")?;
    Ok(())
}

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

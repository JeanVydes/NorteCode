//! Explicit create versus reopen for the disposable RAEP journal fixture.
//! A missing allocator cannot be reconstructed from leases: released tokens
//! must stay fenced even when the lease table is empty.
use super::{
    ConnectionTrait, DatabaseTransaction, Error, Journal, Policy, SqliteStore, backend, sql,
    unsigned,
};

const FORMAT: i64 = 2;
const SCHEMA: [&str; 4] = [
    include_str!("schema.sql"),
    include_str!("operations/schema.sql"),
    include_str!("operations/replay.sql"),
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
            _ownership: store.ownership.clone(),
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

#[cfg(test)]
#[path = "../../tests/unit/journal_bootstrap.rs"]
mod tests;

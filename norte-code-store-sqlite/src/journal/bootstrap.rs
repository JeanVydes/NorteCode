//! Explicit initialization versus reopen for the RAEP session journal.
//! A missing allocator cannot be reconstructed from leases: released tokens
//! must stay fenced even when the lease table is empty.
use super::{
    ConnectionTrait, DatabaseTransaction, Error, Journal, Policy, SqliteStore, backend,
    policy::RecoveryMode, sql, unsigned,
};

use raep_ports::DurableSessionJournal;
use std::sync::Arc;

use crate::ownership::JOURNAL_MARKER as MARKER;
const FORMAT: i64 = 5;
const SCHEMA: [&str; 4] = [
    include_str!("schema.sql"),
    include_str!("operations/schema.sql"),
    include_str!("operations/replay.sql"),
    "CREATE TABLE raep_journal_format (
        singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
        version INTEGER NOT NULL,
        recovery_mode INTEGER NOT NULL CHECK (recovery_mode IN (1, 2)),
        value_bytes INTEGER NOT NULL, events INTEGER NOT NULL, replay_bytes INTEGER NOT NULL,
        operations INTEGER NOT NULL, pending_items INTEGER NOT NULL, pending_bytes INTEGER NOT NULL,
        retention_millis INTEGER NOT NULL CHECK (retention_millis > 0)
    ) STRICT;
    CREATE TABLE raep_journal_retention (
        resource TEXT PRIMARY KEY REFERENCES raep_journal_heads(resource) ON DELETE CASCADE,
        entries INTEGER NOT NULL CHECK(entries > 0),
        bytes INTEGER NOT NULL CHECK(bytes > 0)
    ) STRICT;",
];

pub(super) enum Access {
    AdoptCopy,
    Create,
    Reopen,
}

fn invalid() -> Error {
    Error::Integrity("incomplete or incompatible journal namespace".into())
}

fn marker(mode: RecoveryMode) -> String {
    format!("{FORMAT}:{}", mode as i64)
}

impl SqliteStore {
    /// Initialize a virgin journal on this store's exclusive host connection.
    /// The marker detects partial namespace loss, not restoration of a whole
    /// database to a point before initialization. Never use as a reopen fallback.
    /// Host sessions with outstanding work cannot recover, retire or claim
    /// another effect until reconciled. The original fenced writer can finish.
    ///
    /// # Errors
    /// Fails on shared or memory stores, invalid policy, existing journal
    /// state, or an unsuccessful transaction.
    pub async fn initialize_session_journal(
        &self,
        policy: Policy,
    ) -> Result<Arc<dyn DurableSessionJournal>, Error> {
        self.host_journal(policy, Access::Create, None).await
    }

    /// Open the same journal without creating, repairing or resizing it.
    /// This validates the namespace, host quarantine and allocator, not
    /// external effects. Pending work remains available for inspection.
    ///
    /// # Errors
    /// Fails without exclusive ownership, on missing or incompatible metadata
    /// (including retention and limits), or if validation cannot complete.
    pub async fn open_session_journal(
        &self,
        policy: Policy,
    ) -> Result<Arc<dyn DurableSessionJournal>, Error> {
        self.host_journal(policy, Access::Reopen, None).await
    }

    /// Check the whole validated journal before starting a single host.
    /// Unfinished operations or unobserved executions require reconciliation
    /// before exposing a server that could resume them. No lease is acquired,
    /// input decoded or operation changed. This startup snapshot cannot guard
    /// a live server's later loss and reacquisition of an ownership fence.
    ///
    /// # Errors
    /// Fails without exclusive ownership or if the index cannot be read.
    pub async fn session_journal_requires_reconciliation(&self) -> Result<bool, Error> {
        self.require_journal_owner()?;
        let pending = self
            .db
            .query_one_raw(sql(
                "SELECT 1 FROM main.raep_journal_operations INDEXED BY raep_journal_unresolved
             WHERE phase <> 'settled' OR execution IS NOT NULL LIMIT 1",
                [],
            ))
            .await
            .map_err(backend)?;
        Ok(pending.is_some())
    }

    fn require_journal_owner(&self) -> Result<(), Error> {
        if !self.ownership.can_open_journal() {
            return Err(Error::Integrity("exclusive journal owner required".into()));
        }
        Ok(())
    }

    pub(super) async fn host_journal(
        &self,
        policy: Policy,
        access: Access,
        terminal: Option<super::TerminalObserver>,
    ) -> Result<Arc<dyn DurableSessionJournal>, Error> {
        self.require_journal_owner()?;
        let now = || chrono::Utc::now().timestamp_millis();
        let mut journal =
            Journal::bootstrap(self, now, policy, access, RecoveryMode::Quarantine).await?;
        journal.terminal = terminal;
        Ok(Arc::new(journal))
    }
}

// Low-level tests deliberately exercise independent pools and synthetic clocks.
#[cfg(test)]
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
        Self::bootstrap(
            store,
            now_millis,
            policy,
            Access::Create,
            RecoveryMode::Contract,
        )
        .await
    }

    pub(super) async fn open_with(
        store: &SqliteStore,
        now_millis: F,
        policy: Policy,
    ) -> Result<Self, Error> {
        Self::bootstrap(
            store,
            now_millis,
            policy,
            Access::Reopen,
            RecoveryMode::Contract,
        )
        .await
    }
}

impl<F: Fn() -> i64 + Sync> Journal<F> {
    async fn bootstrap(
        store: &SqliteStore,
        now_millis: F,
        policy: Policy,
        access: Access,
        mode: RecoveryMode,
    ) -> Result<Self, Error> {
        let values = policy.parameters()?;
        let journal = Self {
            terminal: None,
            policy,
            mode,
            db: store.connection(),
            now_millis,
            _ownership: store.ownership.clone(),
        };
        let tx = journal.writer().await?;
        let expected = layout();
        if matches!(access, Access::Create | Access::AdoptCopy) {
            let existing = tx
                .query_one_raw(sql(
                    "SELECT 1 FROM main.settings WHERE key = ?",
                    [MARKER.into()],
                ))
                .await
                .map_err(backend)?;
            if existing.is_some() || !inventory(&tx, 1).await?.is_empty() {
                return Err(invalid());
            }
            if matches!(access, Access::AdoptCopy) {
                super::adoption::install(&tx).await?;
            }
            for ddl in SCHEMA {
                tx.execute_unprepared(ddl).await.map_err(backend)?;
            }
            tx.execute_raw(sql(
                "INSERT INTO raep_journal_format(singleton, version, recovery_mode, value_bytes, events, replay_bytes,
                 operations, pending_items, pending_bytes, retention_millis)
                 VALUES(1, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                [FORMAT, mode as i64].into_iter().chain(values).map(Into::into),
            ))
            .await
            .map_err(backend)?;
            tx.execute_raw(sql(
                "INSERT INTO main.settings(key, value) VALUES(?, ?)",
                [MARKER.into(), marker(mode).into()],
            ))
            .await
            .map_err(backend)?;
        }
        let limit = expected.len().checked_add(1).ok_or_else(invalid)?;
        if inventory(&tx, limit).await? != expected {
            return Err(invalid());
        }
        validate_allocator(&tx, values, mode).await?;
        tx.commit().await.map_err(backend)?;
        Ok(journal)
    }
}

// Compare complete, static CREATE statements, not just names.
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
    // Nothing in temp may shadow the unqualified journal queries. Include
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

async fn validate_allocator(
    tx: &DatabaseTransaction,
    values: [i64; 7],
    mode: RecoveryMode,
) -> Result<(), Error> {
    let row = tx
        .query_one_raw(sql(
            "SELECT g.last_fence FROM raep_journal_generation g
         JOIN raep_journal_format f ON f.singleton = g.singleton
         WHERE g.singleton = 1 AND f.version = ? AND f.recovery_mode = ?
           AND f.value_bytes = ? AND f.events = ? AND f.replay_bytes = ?
           AND f.operations = ? AND f.pending_items = ? AND f.pending_bytes = ?
           AND f.retention_millis = ?
           AND EXISTS (SELECT 1 FROM main.settings WHERE key = ?
             AND typeof(value) = 'text' AND value = ? COLLATE BINARY)
           AND NOT EXISTS (SELECT 1 FROM raep_journal_leases WHERE fence > g.last_fence)",
            [FORMAT, mode as i64]
                .into_iter()
                .chain(values)
                .map(sea_orm::Value::from)
                .chain([MARKER.into(), marker(mode).into()]),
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

//! Fenced RAEP 2 journal ownership and stream identity. This is not a host
//! writer lock: a protocol lease cannot fence a model call or a transcript save.

use raep_ports::{DurableStorageError as Error, OwnershipLease};
use raep_types_v2::{SessionId, StreamId};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, QueryResult,
    SqliteTransactionMode, Statement, TransactionOptions, TransactionTrait, Value,
};

use crate::SqliteStore;

const MAX_ID_BYTES: usize = 512;

struct Journal<F> {
    db: DatabaseConnection,
    now_millis: F,
    policy: Policy,
    _ownership: crate::ownership::Ownership,
}

fn backend(error: impl std::fmt::Display) -> Error {
    Error::Backend(error.to_string())
}

fn sql(query: &str, values: impl IntoIterator<Item = Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Sqlite, query, values)
}

fn encoded(value: u64) -> Value {
    value.to_be_bytes().to_vec().into()
}

fn unsigned(row: &QueryResult, column: &str) -> Result<u64, Error> {
    let bytes: Vec<u8> = row.try_get("", column).map_err(backend)?;
    bytes
        .try_into()
        .map(u64::from_be_bytes)
        .map_err(|_| Error::Integrity(format!("invalid width for {column}")))
}

async fn next_fence(tx: &DatabaseTransaction) -> Result<u64, Error> {
    let row = tx
        .query_one_raw(sql(
            "SELECT last_fence FROM raep_journal_generation WHERE singleton = 1",
            [],
        ))
        .await
        .map_err(backend)?
        .ok_or_else(|| Error::Integrity("missing journal generation".into()))?;
    let next = unsigned(&row, "last_fence")?
        .checked_add(1)
        .ok_or_else(|| Error::Integrity("journal fence space exhausted".into()))?;
    let changed = tx
        .execute_raw(sql(
            "UPDATE raep_journal_generation SET last_fence = ? WHERE singleton = 1",
            [encoded(next)],
        ))
        .await
        .map_err(backend)?;
    if changed.rows_affected() != 1 {
        return Err(Error::Integrity("journal generation not advanced".into()));
    }
    Ok(next)
}

impl<F: Fn() -> i64 + Sync> Journal<F> {
    // Take SQLite's writer slot before sampling time or reading a generation;
    // a competing pool cannot replace the lease between check and mutation.
    async fn writer(&self) -> Result<DatabaseTransaction, Error> {
        self.db
            .begin_with_options(TransactionOptions {
                sqlite_transaction_mode: Some(SqliteTransactionMode::Immediate),
                ..TransactionOptions::default()
            })
            .await
            .map_err(backend)
    }

    async fn acquire(
        &self,
        resource: &str,
        owner: &str,
        ttl_millis: i64,
    ) -> Result<OwnershipLease, Error> {
        if !(1..=MAX_ID_BYTES).contains(&owner.len())
            || ttl_millis <= 0
            || resource.len() > MAX_ID_BYTES
        {
            return Err(backend("invalid journal lease parameters"));
        }
        let session = SessionId::new(resource).map_err(backend)?;
        let tx = self.writer().await?;
        let now = (self.now_millis)();
        let expires_at_millis = now
            .checked_add(ttl_millis)
            .ok_or_else(|| backend("lease deadline overflow"))?;
        let current = tx
            .query_one_raw(sql(
                "SELECT owner, fence FROM raep_journal_leases
             WHERE resource = ? AND expires_at > ?",
                [session.as_str().into(), now.into()],
            ))
            .await
            .map_err(backend)?;
        let fencing_token = if let Some(row) = current {
            if row.try_get::<String>("", "owner").map_err(backend)? != owner {
                return Err(Error::LeaseHeld);
            }
            unsigned(&row, "fence")?
        } else {
            next_fence(&tx).await?
        };
        let lease = OwnershipLease {
            resource: resource.to_owned(),
            owner: owner.to_owned(),
            fencing_token,
            expires_at_millis,
        };
        save_lease(&tx, &lease).await?;
        tx.commit().await.map_err(backend)?;
        Ok(lease)
    }

    // A stale release is idempotent, never a release of a successor's lease.
    async fn release(&self, lease: &OwnershipLease) -> Result<(), Error> {
        if lease.resource.len() > MAX_ID_BYTES || lease.owner.len() > MAX_ID_BYTES {
            return Err(backend("oversized journal lease"));
        }
        self.db
            .execute_raw(sql(
                "DELETE FROM raep_journal_leases WHERE resource = ? AND owner = ? AND fence = ?",
                [
                    lease.resource.as_str().into(),
                    lease.owner.as_str().into(),
                    encoded(lease.fencing_token),
                ],
            ))
            .await
            .map_err(backend)?;
        Ok(())
    }

    async fn fenced(
        &self,
        resource: &str,
        fencing_token: u64,
    ) -> Result<DatabaseTransaction, Error> {
        if resource.len() > MAX_ID_BYTES {
            return Err(Error::StaleOwner { fencing_token });
        }
        let tx = self.writer().await?;
        let current = tx
            .query_one_raw(sql(
                "SELECT 1 FROM raep_journal_leases
             WHERE resource = ? AND fence = ? AND expires_at > ?",
                [
                    resource.into(),
                    encoded(fencing_token),
                    (self.now_millis)().into(),
                ],
            ))
            .await
            .map_err(backend)?;
        if current.is_none() {
            return Err(Error::StaleOwner { fencing_token });
        }
        Ok(tx)
    }

    #[cfg(test)]
    async fn head(&self, resource: &str, token: u64) -> Result<(StreamId, u64), Error> {
        let tx = self.fenced(resource, token).await?;
        let head = ensure_head(&tx, resource).await?;
        tx.commit().await.map_err(backend)?;
        Ok(head)
    }

    async fn remove(&self, resource: &str, token: u64) -> Result<(), Error> {
        let tx = self.fenced(resource, token).await?;
        operations::retire(&tx, resource).await?;
        tx.execute_raw(sql(
            "DELETE FROM raep_journal_heads WHERE resource = ?",
            [resource.into()],
        ))
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)
    }
}

async fn ensure_head(tx: &DatabaseTransaction, resource: &str) -> Result<(StreamId, u64), Error> {
    if let Some(head) = read_head(tx, resource).await? {
        return Ok(head);
    }
    let stream = StreamId::generate();
    tx.execute_raw(sql(
        "INSERT INTO raep_journal_heads (resource, stream, high_water) VALUES (?, ?, ?)",
        [resource.into(), stream.as_str().into(), encoded(0)],
    ))
    .await
    .map_err(backend)?;
    Ok((stream, 0))
}

async fn read_head(
    tx: &DatabaseTransaction,
    resource: &str,
) -> Result<Option<(StreamId, u64)>, Error> {
    let row = tx
        .query_one_raw(sql(
            "SELECT CASE WHEN length(CAST(stream AS BLOB)) <= ? THEN stream END AS stream,
                 high_water FROM raep_journal_heads WHERE resource = ?",
            [
                i64::try_from(MAX_ID_BYTES).map_err(backend)?.into(),
                resource.into(),
            ],
        ))
        .await
        .map_err(backend)?;
    row.map(|row| {
        let stream = row
            .try_get::<Option<String>>("", "stream")
            .map_err(backend)?
            .ok_or_else(|| Error::Integrity("oversized journal stream".into()))?;
        let stream =
            StreamId::new(stream).map_err(|_| Error::Integrity("invalid journal stream".into()))?;
        Ok((stream, unsigned(&row, "high_water")?))
    })
    .transpose()
}

async fn save_lease(tx: &DatabaseTransaction, lease: &OwnershipLease) -> Result<(), Error> {
    let changed = tx
        .execute_raw(sql(
            "INSERT INTO raep_journal_leases (resource, owner, fence, expires_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(resource) DO UPDATE SET
            owner = excluded.owner, fence = excluded.fence,
            expires_at = excluded.expires_at",
            [
                lease.resource.as_str().into(),
                lease.owner.as_str().into(),
                encoded(lease.fencing_token),
                lease.expires_at_millis.into(),
            ],
        ))
        .await
        .map_err(backend)?;
    if changed.rows_affected() != 1 {
        return Err(Error::Integrity("journal lease not stored".into()));
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/journal.rs"]
mod tests;

mod bootstrap;

mod policy;
use policy::Policy;

mod operations;

// Expose only the journal trait, not the concrete writer or its connection.
#[cfg(feature = "journal-fixture")]
/// Explicit fixture factory for cross-process RAEP integration tests.
pub mod fixture {
    use std::sync::Arc;

    use raep_ports::{DurableSessionJournal, DurableStorageError};

    use super::{Journal, SqliteStore};

    fn now_millis() -> i64 {
        chrono::Utc::now().timestamp_millis()
    }

    /// Initialize a virgin journal namespace in a disposable test database.
    ///
    /// # Errors
    /// Returns a storage error if initialization fails or the namespace exists.
    pub async fn create(
        store: &SqliteStore,
    ) -> Result<Arc<dyn DurableSessionJournal>, DurableStorageError> {
        Ok(Arc::new(Journal::create(store, now_millis).await?))
    }

    /// Validate and reopen an existing disposable journal, without repairing it.
    ///
    /// # Errors
    /// Returns a storage error if the journal is unavailable or incompatible.
    pub async fn open(
        store: &SqliteStore,
    ) -> Result<Arc<dyn DurableSessionJournal>, DurableStorageError> {
        Ok(Arc::new(Journal::open(store, now_millis).await?))
    }
}

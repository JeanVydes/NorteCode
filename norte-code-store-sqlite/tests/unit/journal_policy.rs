//! Versioned physical profile for the disposable journal. Per-call recovery
//! limits only narrow a read; they never define how many records we retain.
use super::{ConnectionTrait, DatabaseTransaction, Error, QueryResult, backend, sql};

pub(super) const MAX_VALUE: usize = 2 * 1024 * 1024;
pub(super) const MAX_OPERATIONS: usize = 32;
const MAX_EVENTS: usize = 256;
const MAX_AGGREGATE: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(super) struct Policy {
    pub(super) value_bytes: usize,
    pub(super) events: usize,
    pub(super) replay_bytes: usize,
    pub(super) operations: usize,
    pub(super) pending_items: usize,
    pub(super) pending_bytes: usize,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            value_bytes: MAX_VALUE,
            events: 4,
            replay_bytes: MAX_AGGREGATE,
            operations: MAX_OPERATIONS,
            pending_items: MAX_OPERATIONS,
            pending_bytes: MAX_AGGREGATE,
        }
    }
}

fn invalid() -> Error {
    Error::Integrity("invalid journal storage budget".into())
}

pub(super) fn length(row: &QueryResult, column: &str) -> Result<usize, Error> {
    let n: i64 = row.try_get("", column).map_err(backend)?;
    usize::try_from(n).map_err(|_| invalid())
}

impl Policy {
    // Exact equality on reopen: no implicit expansion, truncation or change
    // of what counts as a recoverable reservation.
    pub(super) fn parameters(self) -> Result<[i64; 6], Error> {
        let bounded = |n, limit| {
            if (1..=limit).contains(&n) {
                i64::try_from(n).map_err(backend)
            } else {
                Err(invalid())
            }
        };
        Ok([
            bounded(self.value_bytes, MAX_VALUE)?,
            bounded(self.events, MAX_EVENTS)?,
            bounded(self.replay_bytes, MAX_AGGREGATE)?,
            bounded(self.operations, MAX_OPERATIONS)?,
            bounded(self.pending_items, self.operations)?,
            bounded(self.pending_bytes, MAX_AGGREGATE)?,
        ])
    }

    // Only lengths and counts cross the driver boundary before projection.
    // Restrict even the input to aggregation, including on malformed stores.
    // The pending budget covers every field fetched in receipt::snapshot;
    // settled receipts without a live execution consume no pending bytes.
    pub(super) async fn index(
        self,
        tx: &DatabaseTransaction,
        session: &str,
    ) -> Result<Index, Error> {
        let limit = self.operations.checked_add(1).ok_or_else(invalid)?;
        let row = tx
            .query_one_raw(sql(
            "SELECT COUNT(*) AS operations,
               COUNT(*) FILTER (WHERE phase = 'flight') AS interrupted,
               COUNT(*) FILTER (WHERE submitted) AS submissions,
               COUNT(*) FILTER (WHERE active) AS executions,
               ifnull(MAX(max(key_size, fingerprint_size, prepared_size, execution_size,
                   checkpoint_size, outcome_size, contract_size, interaction_size)),0) AS largest,
               ifnull(SUM(key_size + fingerprint_size + prepared_size + execution_size +
                   checkpoint_size) FILTER (WHERE submitted OR active),0) AS pending_bytes
             FROM (
               SELECT phase, prepared IS NOT NULL AS submitted, execution IS NOT NULL AS active,
                 length(operation) AS key_size, length(fingerprint) AS fingerprint_size,
                 ifnull(length(prepared),0) AS prepared_size, ifnull(length(checkpoint),0) AS checkpoint_size,
                 ifnull(length(CAST(execution AS BLOB)),0) AS execution_size,
                 ifnull(length(CAST(interaction AS BLOB)),0) AS interaction_size,
                 ifnull(length(outcome),0) AS outcome_size, ifnull(length(contract),0) AS contract_size
               FROM raep_journal_operations WHERE resource = ? LIMIT ?
             )",
            [session.into(), i64::try_from(limit).map_err(backend)?.into()],
            ))
            .await
            .map_err(backend)?
            .ok_or_else(invalid)?;
        let index = Index {
            operations: length(&row, "operations")?,
            interrupted: u64::try_from(length(&row, "interrupted")?).map_err(backend)?,
            submissions: length(&row, "submissions")?,
            executions: length(&row, "executions")?,
        };
        if length(&row, "largest")? > self.value_bytes {
            return Err(Error::Integrity("oversized pending journal value".into()));
        }
        for (used, max) in [
            (index.operations, self.operations),
            (index.submissions.max(index.executions), self.pending_items),
            (length(&row, "pending_bytes")?, self.pending_bytes),
        ] {
            if used > max {
                return Err(Error::Capacity { max });
            }
        }
        Ok(index)
    }
}

pub(super) struct Index {
    pub(super) operations: usize,
    pub(super) interrupted: u64,
    submissions: usize,
    executions: usize,
}

impl Index {
    pub(super) fn pending(&self, max: usize) -> Result<i64, Error> {
        if self.submissions > max || self.executions > max {
            return Err(Error::RecoveryLimit { max });
        }
        let total = self
            .submissions
            .checked_add(self.executions)
            .ok_or_else(invalid)?;
        i64::try_from(total).map_err(backend)
    }
}

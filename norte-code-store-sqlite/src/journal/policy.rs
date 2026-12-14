//! Versioned physical profile for the journal. Per-call recovery
//! limits only narrow a read; they never define how many records we retain.
use super::{ConnectionTrait, DatabaseTransaction, Error, QueryResult, backend, sql};
use std::time::Duration;

pub(super) const MAX_VALUE: usize = 2 * 1024 * 1024;
const MAX_OPERATIONS: usize = 1024;
const MAX_EVENTS: usize = 10_000;
const MAX_AGGREGATE: usize = 16 * 1024 * 1024;

// Public host opens cannot opt into automatic stable-key dispatch. Only the
// independent storage contract tests have a runtime allowed to reconcile.
#[derive(Clone, Copy)]
#[repr(i64)]
pub(super) enum RecoveryMode {
    Quarantine = 1,
    #[cfg(test)]
    Contract = 2,
}

impl RecoveryMode {
    // The writer already checked the fence. Keep lookup and any subsequent
    // claim in that transaction. This is unavailability, not a receipt.
    pub(super) async fn require_settled(
        self,
        tx: &DatabaseTransaction,
        session: &str,
    ) -> Result<(), Error> {
        match self {
            #[cfg(test)]
            Self::Contract => return Ok(()),
            Self::Quarantine => {}
        }
        let pending = tx
            .query_one_raw(sql(
                "SELECT 1 FROM main.raep_journal_operations INDEXED BY raep_journal_unresolved
                 WHERE resource = ? AND (phase <> 'settled' OR execution IS NOT NULL) LIMIT 1",
                [session.into()],
            ))
            .await
            .map_err(backend)?;
        if pending.is_some() {
            return Err(Error::Backend("session requires reconciliation".into()));
        }
        Ok(())
    }
}

/// Required per-session journal limits, checked at initialization and reopen.
/// A caller must bound encoded outcomes, including failures, by `value_bytes`.
/// Each field is at most 2 MiB and at least 1 KiB of capacity is required.
/// The product `operations * value_bytes` cannot exceed 16 MiB. This budgets
/// all outcomes independently of pending work before admission. Limits bound
/// encoded payloads, not database pages, available disk or external effects.
#[derive(Clone, Copy, Debug)]
pub struct SessionJournalPolicy {
    /// Maximum bytes per encoded field, including a whole replay envelope.
    pub value_bytes: usize,
    /// Maximum retained replay events, subject also to the byte limit.
    pub events: usize,
    /// Bytes for envelopes plus operation keys and observation cursors.
    pub replay_bytes: usize,
    /// Maximum retained operations, including in-flight and settled receipts.
    pub operations: usize,
    /// Maximum pending items independently in each recovery list.
    pub pending_items: usize,
    /// Combined bytes for both pending lists, including their keys.
    pub pending_bytes: usize,
    /// Minimum receipt lifetime, a positive whole number of milliseconds.
    pub receipt_retention: Duration,
}

/// Exact format and limits for the durable host, not a volatile fallback.
pub const SESSION_JOURNAL_POLICY: SessionJournalPolicy = SessionJournalPolicy {
    value_bytes: 128 * 1024,
    events: 2_000,
    replay_bytes: 8 * 1024 * 1024,
    operations: 128,
    pending_items: 128,
    pending_bytes: 16 * 1024 * 1024,
    receipt_retention: std::time::Duration::from_hours(24),
};

#[cfg(test)]
impl Default for SessionJournalPolicy {
    fn default() -> Self {
        const OPERATIONS: usize = 32;
        Self {
            value_bytes: MAX_AGGREGATE / OPERATIONS,
            events: 4,
            replay_bytes: MAX_AGGREGATE,
            operations: OPERATIONS,
            pending_items: OPERATIONS,
            pending_bytes: MAX_AGGREGATE,
            receipt_retention: Duration::from_millis(20),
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

impl SessionJournalPolicy {
    pub(super) fn retention_millis(self) -> Result<i64, Error> {
        let ttl = self.receipt_retention;
        if ttl.is_zero() || !ttl.subsec_nanos().is_multiple_of(1_000_000) {
            return Err(invalid());
        }
        i64::try_from(ttl.as_millis()).map_err(|_| invalid())
    }

    // Exact equality on reopen: no implicit expansion, truncation or change
    // of what counts as a recoverable reservation.
    pub(super) fn parameters(self) -> Result<[i64; 7], Error> {
        // Each operation has at most four variable fields: key, intent OR
        // outcome, execution and checkpoint. Bound each entire column, even
        // when every slot settles at maximum size. No late byte eviction.
        if self.value_bytes < 1024
            || self
                .operations
                .checked_mul(self.value_bytes)
                .is_none_or(|n| n > MAX_AGGREGATE)
        {
            return Err(invalid());
        }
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
            self.retention_millis()?,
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

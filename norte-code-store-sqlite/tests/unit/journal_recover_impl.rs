//! Restore one coherent snapshot under a live writer. Selecting a tail is
//! read-only: only a successful full recovery changes interrupted admissions.

use super::{
    ConnectionTrait, DatabaseTransaction, Error, Journal, MAX_OPERATIONS, QueryResult,
    append::RETAINED_ENTRIES,
    backend, challenges,
    codec::{MAX_ROW_BYTES, parse_key},
    decode, receipt, sql,
};
use crate::journal::{encoded, ensure_head, unsigned};
use raep_ports::{JournalEntry, JournalRecovery, ObservationCursor, PendingWork};
use raep_types_v2::{ResourceRef, StreamId};

fn invalid() -> Error {
    Error::Integrity("invalid retained journal state".into())
}

fn size(row: &QueryResult, column: &str) -> Result<usize, Error> {
    let value: i64 = row.try_get("", column).map_err(backend)?;
    let bytes = usize::try_from(value).map_err(|_| invalid())?;
    if bytes > MAX_ROW_BYTES {
        return Err(invalid());
    }
    Ok(bytes)
}

impl<F: Fn() -> i64 + Sync> Journal<F> {
    pub(super) async fn recover(
        &self,
        session: &str,
        max_entries: usize,
        max_bytes: usize,
        max_operations: usize,
        token: u64,
    ) -> Result<JournalRecovery, Error> {
        if max_entries == 0 || max_bytes == 0 || max_operations == 0 {
            return Err(Error::RecoveryLimit { max: 0 });
        }
        let tx = self.fenced(session, token).await?;
        let (stream, high_water) = ensure_head(&tx, session).await?;
        let max = max_operations.min(MAX_OPERATIONS);
        let interrupted = operation_bounds(&tx, session, max).await?;
        let tail = select_tail(&tx, session, high_water, max_entries, max_bytes).await?;
        if challenges(&tx, session).await?.unresolved_count() > max {
            return Err(Error::RecoveryLimit { max });
        }
        let work = receipt::snapshot(&tx, session, max).await?;
        validate_work(&work, session)?;
        let entries = load_tail(&tx, session, &stream, &tail).await?;

        let changed = tx
            .execute_raw(sql(
                "UPDATE raep_journal_operations SET phase = 'uncertain'
             WHERE resource = ? AND phase = 'flight'",
                [session.into()],
            ))
            .await
            .map_err(backend)?;
        if changed.rows_affected() != interrupted {
            return Err(invalid());
        }
        tx.commit().await.map_err(backend)?;
        Ok(JournalRecovery {
            stream,
            high_water,
            entries,
            pending_submissions: work.submissions,
            pending_executions: work.executions,
        })
    }
}

// Unlike pending_work, recovery is bounded by ALL admissions, even terminal
// receipts. Fetch only sizes and flight markers until the budget is proven.
async fn operation_bounds(
    tx: &DatabaseTransaction,
    session: &str,
    max: usize,
) -> Result<u64, Error> {
    let limit = max.checked_add(1).ok_or_else(invalid)?;
    let rows = tx
        .query_all_raw(sql(
            "SELECT phase = 'flight' AS interrupted,
                max(length(operation), ifnull(length(prepared), 0),
                    ifnull(length(checkpoint), 0), ifnull(length(outcome), 0),
                    ifnull(length(contract), 0),
                    ifnull(length(CAST(execution AS BLOB)), 0)) AS largest
         FROM raep_journal_operations WHERE resource = ? LIMIT ?",
            [
                session.into(),
                i64::try_from(limit).map_err(backend)?.into(),
            ],
        ))
        .await
        .map_err(backend)?;
    if rows.len() > max {
        return Err(Error::RecoveryLimit { max });
    }
    if let Some(row) = tx
        .query_one_raw(sql(
            "SELECT length(ledger) AS bytes FROM raep_journal_interactions WHERE resource = ?",
            [session.into()],
        ))
        .await
        .map_err(backend)?
    {
        size(&row, "bytes")?;
    }
    let mut count = 0u64;
    for row in rows {
        size(&row, "largest")?;
        if row.try_get::<bool>("", "interrupted").map_err(backend)? {
            count = count.checked_add(1).ok_or_else(invalid)?;
        }
    }
    Ok(count)
}

fn validate_work(work: &PendingWork, session: &str) -> Result<(), Error> {
    // A prepared submission must be resumable by the reference server.
    // Other operations may address a different resource within this session.
    for prepared in &work.submissions {
        if !matches!(prepared.key.resource(), ResourceRef::Session(id) if id.as_str() == session) {
            return Err(invalid());
        }
    }
    for run in &work.executions {
        if run
            .last_lifecycle
            .as_ref()
            .is_some_and(raep_types_v2::ExecutionLifecycle::is_settled)
            || (run.cursor.is_none() && run.last_lifecycle.is_some())
            || (run.output_cursor.is_some() && (run.contract.is_none() || run.cursor.is_none()))
        {
            return Err(invalid());
        }
    }
    Ok(())
}

async fn select_tail(
    tx: &DatabaseTransaction,
    session: &str,
    high_water: u64,
    max_entries: usize,
    max_bytes: usize,
) -> Result<Vec<u64>, Error> {
    // The fixture evicts only by count. Missing positions inside the
    // physical suffix are corruption, not permission to substitute a cursor.
    let rows = tx
        .query_all_raw(sql(
            "SELECT seq, length(envelope) AS bytes,
                max(ifnull(length(operation), 0),
                    ifnull(length(CAST(cursor AS BLOB)), 0)) AS sidecar
         FROM raep_journal_entries WHERE resource = ? ORDER BY seq DESC LIMIT ?",
            [
                session.into(),
                i64::try_from(RETAINED_ENTRIES + 1).map_err(backend)?.into(),
            ],
        ))
        .await
        .map_err(backend)?;
    if u64::try_from(rows.len()).map_err(backend)? != high_water.min(RETAINED_ENTRIES) {
        return Err(invalid());
    }
    let mut positions = Vec::new();
    let mut expected = high_water;
    let mut remaining = max_bytes;
    for (index, row) in rows.into_iter().enumerate() {
        let sequence = unsigned(&row, "seq")?;
        if sequence != expected {
            return Err(invalid());
        }
        expected = expected.checked_sub(1).ok_or_else(invalid)?;
        let bytes = size(&row, "bytes")?;
        size(&row, "sidecar")?;
        if bytes == 0 {
            return Err(invalid());
        }
        // Never skip a large envelope to fit a smaller, older event.
        if index != positions.len() || index >= max_entries {
            continue;
        }
        if let Some(rest) = remaining.checked_sub(bytes) {
            remaining = rest;
            positions.push(sequence);
        } else if positions.is_empty() {
            return Err(Error::RecoveryLimit { max: max_bytes });
        }
    }
    positions.reverse();
    Ok(positions)
}

async fn load_tail(
    tx: &DatabaseTransaction,
    session: &str,
    stream: &StreamId,
    positions: &[u64],
) -> Result<Vec<JournalEntry>, Error> {
    let Some(&first) = positions.first() else {
        return Ok(Vec::new());
    };
    let rows = tx
        .query_all_raw(sql(
            "SELECT seq, envelope, operation, cursor FROM raep_journal_entries
         WHERE resource = ? AND seq >= ? ORDER BY seq ASC LIMIT ?",
            [
                session.into(),
                encoded(first),
                i64::try_from(positions.len()).map_err(backend)?.into(),
            ],
        ))
        .await
        .map_err(backend)?;
    if rows.len() != positions.len() {
        return Err(invalid());
    }
    let mut entries = Vec::with_capacity(rows.len());
    for (row, &sequence) in rows.into_iter().zip(positions) {
        let envelope: Vec<u8> = row.try_get("", "envelope").map_err(backend)?;
        let key: Option<Vec<u8>> = row.try_get("", "operation").map_err(backend)?;
        let cursor: Option<String> = row.try_get("", "cursor").map_err(backend)?;
        let entry = JournalEntry {
            envelope: decode(&envelope)?,
            operation: key.as_deref().map(parse_key).transpose()?,
            cursor: cursor
                .map(ObservationCursor::new)
                .transpose()
                .map_err(|_| invalid())?,
        };
        entry.validate()?;
        if unsigned(&row, "seq")? != sequence
            || entry.sequence() != sequence
            || entry.stream() != stream
            || entry.session().as_str() != session
        {
            return Err(invalid());
        }
        entries.push(entry);
    }
    Ok(entries)
}

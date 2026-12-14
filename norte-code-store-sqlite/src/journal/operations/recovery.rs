//! Restore one coherent snapshot under a live writer. Selecting a tail is
//! read-only: only a successful full recovery changes interrupted admissions.

use super::{
    ConnectionTrait, DatabaseTransaction, Error, Journal, backend, challenges, codec::parse_key,
    decode, receipt, retention::select_tail, sql,
};
use crate::journal::{encoded, ensure_head, unsigned};
use raep_ports::{JournalEntry, JournalRecovery, ObservationCursor, PendingWork};
use raep_types_v2::{ResourceRef, StreamId};

fn invalid() -> Error {
    Error::Integrity("invalid retained journal state".into())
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
        self.mode.require_settled(&tx, session).await?;
        let (stream, high_water) = ensure_head(&tx, session).await?;
        let max = max_operations.min(self.policy.operations);
        let index = self.policy.index(&tx, session).await?;
        if index.operations > max {
            return Err(Error::RecoveryLimit { max });
        }
        let tail = select_tail(
            &tx,
            session,
            high_water,
            self.policy,
            max_entries,
            max_bytes,
        )
        .await?;
        if challenges(&tx, session).await?.unresolved_count() > max {
            return Err(Error::RecoveryLimit { max });
        }
        let work = receipt::snapshot(&tx, session, index.pending(max)?).await?;
        validate_work(&work, session, high_water)?;
        let entries = load_tail(&tx, session, &stream, &tail).await?;

        let changed = tx
            .execute_raw(sql(
                "UPDATE raep_journal_operations SET phase = 'uncertain'
             WHERE resource = ? AND phase = 'flight'",
                [session.into()],
            ))
            .await
            .map_err(backend)?;
        if changed.rows_affected() != index.interrupted {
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

fn validate_work(work: &PendingWork, session: &str, high_water: u64) -> Result<(), Error> {
    // A prepared submission must be resumable by the reference server.
    // Other operations may address a different resource within this session.
    for prepared in &work.submissions {
        if !matches!(prepared.key.resource(), ResourceRef::Session(id) if id.as_str() == session) {
            return Err(invalid());
        }
    }
    for run in &work.executions {
        // Acceptance alone publishes nothing. A cursor, however, is committed
        // with an event and cannot belong to a fresh, zero-water stream.
        if high_water == 0 && run.cursor.is_some() {
            return Err(invalid());
        }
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

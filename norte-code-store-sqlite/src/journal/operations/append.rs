//! A single fenced writer publishes a sequence, its exact event, and the
//! corresponding receipt and observation projections in one transaction.

use super::{
    Binding, ConnectionTrait, DatabaseTransaction, Error, Fingerprint, Journal, OperationKey,
    backend, challenges, encode, key_bytes, receipt, retention, save_challenges, sql,
};
use crate::journal::{encoded, read_head};
use raep_ports::{JournalEntry, ObservationCursor};
use raep_types_v2::{Event, InvocationOutcome, Response};

struct Settlement<'a> {
    key: &'a OperationKey,
    fingerprint: &'a Fingerprint,
    outcome: &'a Response,
    recorded_at: i64,
}

impl<F: Fn() -> i64 + Sync> Journal<F> {
    pub(super) async fn append(&self, entry: &JournalEntry, token: u64) -> Result<(), Error> {
        self.commit_entry(entry, None, token).await
    }

    pub(super) async fn append_and_settle_operation(
        &self,
        entry: &JournalEntry,
        key: &OperationKey,
        fingerprint: &Fingerprint,
        outcome: &Response,
        recorded_at: i64,
        token: u64,
    ) -> Result<(), Error> {
        self.commit_entry(
            entry,
            Some(Settlement {
                key,
                fingerprint,
                outcome,
                recorded_at,
            }),
            token,
        )
        .await
    }

    async fn commit_entry(
        &self,
        entry: &JournalEntry,
        settlement: Option<Settlement<'_>>,
        token: u64,
    ) -> Result<(), Error> {
        let resource = entry.session().as_str();
        let tx = self.fenced(resource, token).await?;
        if let Some(receipt) = &settlement {
            match receipt.outcome {
                Response::Accepted(_) | Response::Invoked(InvocationOutcome::Started(_)) => {
                    entry.validate_submission(receipt.key, receipt.outcome)?;
                }
                _ => entry.validate_operation(receipt.key)?,
            }
        } else {
            entry.validate()?;
        }
        let (stream, high_water) = read_head(&tx, resource)
            .await?
            .ok_or_else(|| Error::Integrity("uninitialized journal stream".into()))?;
        if entry.stream() != &stream {
            return Err(Error::Integrity("wrong journal stream".into()));
        }
        let expected = high_water
            .checked_add(1)
            .ok_or_else(|| Error::Integrity("journal sequence exhausted".into()))?;
        if entry.sequence() != expected {
            return Err(Error::NonContiguous {
                sequence: entry.sequence(),
                expected,
            });
        }

        // Observe closure before resolving a claim: settlement may never
        // recreate a challenge that its execution has already retired.
        let event = &entry.envelope.message;
        if matches!(event, Event::Interaction(_)) || event.is_terminal() {
            let mut ledger = challenges(&tx, resource).await?;
            ledger.observe(event, self.policy.operations)?;
            save_challenges(&tx, resource, &ledger).await?;
        }
        if let Some(receipt) = settlement {
            let binding = Binding {
                session: entry.session(),
                key: receipt.key,
                fingerprint: receipt.fingerprint,
            };
            receipt::stage(&tx, binding, receipt.outcome, receipt.recorded_at).await?;
        }
        advance(&tx, entry).await?;
        self.policy.index(&tx, resource).await?;
        persist(&tx, entry, high_water, self.policy).await?;
        tx.commit().await.map_err(backend)?;
        if event.is_terminal()
            && let (Some(notify), Some(id), Some(cursor)) =
                (&self.terminal, event.execution(), entry.cursor.as_ref())
        {
            notify(entry.session(), id, cursor);
        }
        Ok(())
    }
}

async fn advance(tx: &DatabaseTransaction, entry: &JournalEntry) -> Result<(), Error> {
    let event = &entry.envelope.message;
    let Some(execution) = event.execution() else {
        return Ok(());
    };
    let resource = entry.session().as_str();
    let row = tx
        .query_one_raw(sql(
            "SELECT operation, execution, checkpoint FROM raep_journal_operations
         WHERE resource = ? AND execution = ?
           AND max(length(operation),length(checkpoint)) <=
             (SELECT value_bytes FROM raep_journal_format WHERE singleton=1)",
            [resource.into(), execution.as_str().into()],
        ))
        .await
        .map_err(backend)?
        .ok_or_else(|| Error::Integrity("execution not pending".into()))?;
    let mut run = receipt::checkpoint(&row)?;
    if entry.operation.as_ref().is_some_and(|key| *key != run.key) {
        return Err(Error::Integrity("observation changed operation".into()));
    }
    let cursor = entry
        .cursor
        .as_ref()
        .ok_or_else(|| Error::Integrity("missing checkpoint".into()))?;
    run.advance(event, cursor)?;
    // Leave the settled response and its original retention clock intact.
    let pending = (!event.is_terminal()).then_some(&run);
    let changed = tx
        .execute_raw(sql(
            "UPDATE raep_journal_operations SET execution = ?, checkpoint = ?
         WHERE resource = ? AND execution = ? AND operation = ?",
            [
                pending.map(|p| p.execution_id.as_str()).into(),
                pending.map(encode).transpose()?.into(),
                resource.into(),
                execution.as_str().into(),
                key_bytes(&run.key)?.into(),
            ],
        ))
        .await
        .map_err(backend)?;
    if changed.rows_affected() != 1 {
        return Err(Error::Integrity("lost pending execution".into()));
    }
    Ok(())
}

async fn persist(
    tx: &DatabaseTransaction,
    entry: &JournalEntry,
    high_water: u64,
    policy: crate::journal::Policy,
) -> Result<(), Error> {
    let resource = entry.session().as_str();
    let envelope = encode(&entry.envelope)?;
    let operation = entry.operation.as_ref().map(key_bytes).transpose()?;
    let cursor = entry.cursor.as_ref().map(ObservationCursor::as_str);
    retention::make_room(
        tx,
        resource,
        high_water,
        policy,
        [
            envelope.len(),
            operation.as_ref().map_or(0, Vec::len),
            cursor.map_or(0, str::len),
        ],
    )
    .await?;
    let inserted = tx
        .execute_raw(sql(
            "INSERT INTO raep_journal_entries (resource, seq, envelope, operation, cursor)
         VALUES (?, ?, ?, ?, ?)",
            [
                resource.into(),
                encoded(entry.sequence()),
                envelope.into(),
                operation.into(),
                cursor.into(),
            ],
        ))
        .await
        .map_err(backend)?;
    if inserted.rows_affected() != 1 {
        return Err(Error::Integrity("missing journal entry".into()));
    }
    let updated = tx
        .execute_raw(sql(
            "UPDATE raep_journal_heads SET high_water = ?
         WHERE resource = ? AND stream = ? AND high_water = ?",
            [
                encoded(entry.sequence()),
                resource.into(),
                entry.stream().as_str().into(),
                encoded(high_water),
            ],
        ))
        .await
        .map_err(backend)?;
    if updated.rows_affected() != 1 {
        return Err(Error::Integrity("journal head changed".into()));
    }
    Ok(())
}

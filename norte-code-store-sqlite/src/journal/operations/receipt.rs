//! Standalone receipts do not allocate sequence numbers. Staging borrows a
//! fenced writer so a correlated append can share the exact same commit.

use super::{
    Binding, ConnectionTrait, DatabaseTransaction, Error, Journal, MAX_OPERATIONS, QueryResult,
    backend, challenges,
    codec::{MAX_ROW_BYTES, parse_key},
    decode, encode, key_bytes, mismatch, save_challenges, sql,
};
use raep_core::{Fingerprint, OperationKey};
use raep_ports::{PendingExecution, PendingSubmission, PendingWork};
use raep_types_v2::{ExecutionId, InteractionId, InvocationOutcome, Response};

impl<F: Fn() -> i64 + Sync> Journal<F> {
    pub(super) async fn settle_operation(
        &self,
        binding: Binding<'_>,
        outcome: &Response,
        recorded_at: i64,
        token: u64,
    ) -> Result<(), Error> {
        let tx = self.fenced(binding.session.as_str(), token).await?;
        stage(&tx, binding, outcome, recorded_at).await?;
        tx.commit().await.map_err(backend)
    }

    pub(super) async fn pending_work(
        &self,
        session: &str,
        max: usize,
        token: u64,
    ) -> Result<PendingWork, Error> {
        let tx = self.fenced(session, token).await?;
        let work = snapshot(&tx, session, max).await?;
        tx.commit().await.map_err(backend)?;
        Ok(work)
    }
}

pub(super) async fn stage(
    tx: &DatabaseTransaction,
    binding: Binding<'_>,
    outcome: &Response,
    recorded_at: i64,
) -> Result<(), Error> {
    let session = binding.session.as_str();
    let key = key_bytes(binding.key)?;
    let row = tx
        .query_one_raw(sql(
            "SELECT prepared IS NOT NULL AS submitted, contract, interaction
         FROM raep_journal_operations
         WHERE operation = ? AND resource = ? AND fingerprint = ? AND phase <> 'settled'",
            [
                key.as_slice().into(),
                session.into(),
                binding.fingerprint.as_bytes().as_slice().into(),
            ],
        ))
        .await
        .map_err(backend)?
        .ok_or_else(mismatch)?;
    let interaction: Option<String> = row.try_get("", "interaction").map_err(backend)?;
    if let Some(id) = interaction {
        let mut ledger = challenges(tx, session).await?;
        ledger.settle(
            binding.key,
            &InteractionId::new(id).map_err(|_| mismatch())?,
            outcome,
        )?;
        save_challenges(tx, session, &ledger).await?;
    } else if matches!(outcome, Response::InteractionReceived(_)) {
        return Err(mismatch());
    }
    let execution = pending(&row, binding, outcome)?;
    if let Some(run) = &execution {
        require_unused(tx, session, &run.execution_id).await?;
    }
    let result = tx
        .execute_raw(sql(
            "UPDATE raep_journal_operations
         SET phase = 'settled', outcome = ?, recorded_at = ?, execution = ?, checkpoint = ?,
             prepared = NULL, contract = NULL, interaction = NULL
         WHERE operation = ? AND phase <> 'settled'",
            [
                encode(outcome)?.into(),
                recorded_at.into(),
                execution
                    .as_ref()
                    .map(|run| run.execution_id.as_str())
                    .into(),
                execution.as_ref().map(encode).transpose()?.into(),
                key.into(),
            ],
        ))
        .await
        .map_err(backend)?;
    if result.rows_affected() != 1 {
        return Err(mismatch());
    }
    Ok(())
}

async fn require_unused(
    tx: &DatabaseTransaction,
    session: &str,
    execution: &ExecutionId,
) -> Result<(), Error> {
    let previous = tx
        .query_one_raw(sql(
            "SELECT 1 FROM raep_journal_operations WHERE resource = ? AND execution = ?",
            [session.into(), execution.as_str().into()],
        ))
        .await
        .map_err(backend)?;
    if previous.is_some() {
        return Err(Error::Integrity("execution is already pending".into()));
    }
    Ok(())
}

fn pending(
    row: &QueryResult,
    binding: Binding<'_>,
    outcome: &Response,
) -> Result<Option<PendingExecution>, Error> {
    let submitted: bool = row.try_get("", "submitted").map_err(backend)?;
    let contract: Option<Vec<u8>> = row.try_get("", "contract").map_err(backend)?;
    let execution = match outcome {
        Response::Accepted(accepted) if submitted => &accepted.execution,
        Response::Invoked(InvocationOutcome::Started(id)) if contract.is_some() => id,
        Response::Accepted(_) | Response::Invoked(InvocationOutcome::Started(_)) => {
            return Err(mismatch());
        }
        Response::Rejected(_) => return Ok(None),
        _ if submitted => return Err(mismatch()),
        _ => return Ok(None),
    };
    Ok(Some(PendingExecution {
        execution_id: execution.clone(),
        key: binding.key.clone(),
        contract: contract.as_deref().map(decode).transpose()?,
        cursor: None,
        last_lifecycle: None,
        output_cursor: None,
    }))
}

pub(super) async fn snapshot(
    tx: &DatabaseTransaction,
    session: &str,
    max: usize,
) -> Result<PendingWork, Error> {
    // Count the lists independently. Unlike recovery, a pending snapshot
    // excludes completed work, and an empty snapshot fits a zero budget.
    let counts = tx
        .query_one_raw(sql(
            "SELECT COUNT(*) AS total,
                COUNT(*) FILTER (WHERE prepared IS NOT NULL) AS submissions,
                COUNT(*) FILTER (WHERE execution IS NOT NULL) AS executions,
                MAX(max(length(operation), length(fingerprint),
                    ifnull(length(prepared), 0), ifnull(length(checkpoint), 0),
                    ifnull(length(CAST(execution AS BLOB)), 0))) AS largest
         FROM raep_journal_operations WHERE resource = ?
         AND (prepared IS NOT NULL OR execution IS NOT NULL)",
            [session.into()],
        ))
        .await
        .map_err(backend)?
        .ok_or_else(mismatch)?;
    for column in ["submissions", "executions"] {
        let count: i64 = counts.try_get("", column).map_err(backend)?;
        if usize::try_from(count).map_err(backend)? > max {
            return Err(Error::RecoveryLimit { max });
        }
    }
    let total: i64 = counts.try_get("", "total").map_err(backend)?;
    if total == 0 {
        return Ok(PendingWork::default());
    }
    if usize::try_from(total).map_err(backend)? > MAX_OPERATIONS {
        return Err(Error::RecoveryLimit {
            max: MAX_OPERATIONS,
        });
    }
    let largest: i64 = counts.try_get("", "largest").map_err(backend)?;
    if usize::try_from(largest).map_err(backend)? > MAX_ROW_BYTES {
        return Err(Error::Integrity("oversized pending journal value".into()));
    }
    let rows = tx
        .query_all_raw(sql(
            "SELECT operation, fingerprint, prepared, execution, checkpoint
         FROM raep_journal_operations WHERE resource = ?
         AND (prepared IS NOT NULL OR execution IS NOT NULL) LIMIT ?",
            [session.into(), total.into()],
        ))
        .await
        .map_err(backend)?;
    if i64::try_from(rows.len()).map_err(backend)? != total {
        return Err(Error::Integrity("incomplete pending snapshot".into()));
    }
    let mut work = PendingWork::default();
    for row in rows {
        project(&row, &mut work)?;
    }
    work.executions
        .sort_unstable_by(|a, b| a.execution_id.cmp(&b.execution_id));
    work.submissions.sort_unstable_by(|a, b| a.key.cmp(&b.key));
    Ok(work)
}

fn row_key(row: &QueryResult) -> Result<OperationKey, Error> {
    let bytes: Vec<u8> = row.try_get("", "operation").map_err(backend)?;
    parse_key(&bytes)
}

fn project(row: &QueryResult, work: &mut PendingWork) -> Result<(), Error> {
    let prepared: Option<Vec<u8>> = row.try_get("", "prepared").map_err(backend)?;
    if let Some(prepared) = prepared {
        let (negotiated, input) = decode(&prepared)?;
        let bytes: Vec<u8> = row.try_get("", "fingerprint").map_err(backend)?;
        work.submissions.push(PendingSubmission {
            key: row_key(row)?,
            negotiated,
            input,
            fingerprint: Fingerprint::new(bytes.try_into().map_err(|_| mismatch())?),
        });
    } else {
        work.executions.push(checkpoint(row)?);
    }
    Ok(())
}

pub(super) fn checkpoint(row: &QueryResult) -> Result<PendingExecution, Error> {
    let bytes: Vec<u8> = row.try_get("", "checkpoint").map_err(backend)?;
    let run: PendingExecution = decode(&bytes)?;
    let execution: String = row.try_get("", "execution").map_err(backend)?;
    if run.key != row_key(row)? || run.execution_id.as_str() != execution {
        return Err(Error::Integrity("unbound execution checkpoint".into()));
    }
    Ok(run)
}

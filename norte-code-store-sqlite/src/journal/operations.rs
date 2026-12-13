//! Fenced `SQLite` admission. Only the owner session's retention clock can
//! expire a receipt; a terminal receipt is not a terminal execution.

use super::{ConnectionTrait, DatabaseTransaction, Error, Journal, QueryResult, backend, sql};
use raep_core::{Fingerprint, OperationKey};
use raep_ports::{
    DurableAdmission as Admission, InteractionLedger, OperationIntent, OperationReservation,
};
use raep_types_v2::SessionId;

mod append;
mod codec;
mod port;
mod receipt;
#[path = "../../tests/unit/journal_recover_impl.rs"]
mod recovery;
use codec::{decode, encode, key_bytes};

// Backend policy for this isolated fixture, not a protocol limit.
const MAX_OPERATIONS: usize = 32;

#[derive(Clone, Copy)]
struct Binding<'a> {
    session: &'a SessionId,
    key: &'a OperationKey,
    fingerprint: &'a Fingerprint,
}

impl<'a> From<&'a OperationReservation> for Binding<'a> {
    fn from(request: &'a OperationReservation) -> Self {
        Self {
            session: &request.session,
            key: &request.key,
            fingerprint: &request.fingerprint,
        }
    }
}

fn mismatch() -> Error {
    Error::Integrity("missing, settled or mismatched reservation".into())
}

impl<F: Fn() -> i64 + Sync> Journal<F> {
    async fn reserve_operation(
        &self,
        request: &OperationReservation,
        token: u64,
    ) -> Result<Admission, Error> {
        let tx = self.fenced(request.session.as_str(), token).await?;
        expire(&tx, request).await?;
        let key = key_bytes(&request.key)?;
        let existing = tx
            .query_one_raw(sql(
                "SELECT resource, fingerprint, phase, outcome, interaction
             FROM raep_journal_operations WHERE operation = ?",
                [key.as_slice().into()],
            ))
            .await
            .map_err(backend)?;
        let decision = if let Some(row) = existing {
            classify(&tx, request, &row, &key).await?
        } else if request.allow_effect {
            insert(&tx, request, key).await?
        } else {
            Admission::EffectLimit
        };
        tx.commit().await.map_err(backend)?;
        Ok(decision)
    }

    async fn mark_operation_indeterminate(
        &self,
        binding: Binding<'_>,
        token: u64,
    ) -> Result<(), Error> {
        let tx = self.fenced(binding.session.as_str(), token).await?;
        let result = tx
            .execute_raw(sql(
                "UPDATE raep_journal_operations SET phase = 'uncertain'
             WHERE operation = ? AND resource = ? AND fingerprint = ? AND phase <> 'settled'",
                [
                    key_bytes(binding.key)?.into(),
                    binding.session.as_str().into(),
                    binding.fingerprint.as_bytes().as_slice().into(),
                ],
            ))
            .await
            .map_err(backend)?;
        if result.rows_affected() != 1 {
            return Err(mismatch());
        }
        tx.commit().await.map_err(backend)
    }
}

async fn expire(tx: &DatabaseTransaction, request: &OperationReservation) -> Result<(), Error> {
    if request.retention_millis <= 0 {
        return Err(backend("retention must be positive"));
    }
    // An unrepresentably early cutoff cannot expire any i64 timestamp.
    if let Some(cutoff) = request.now_millis.checked_sub(request.retention_millis) {
        tx.execute_raw(sql(
            "DELETE FROM raep_journal_operations
             WHERE resource = ? AND recorded_at < ? AND execution IS NULL",
            [request.session.as_str().into(), cutoff.into()],
        ))
        .await
        .map_err(backend)?;
    }
    Ok(())
}

async fn classify(
    tx: &DatabaseTransaction,
    request: &OperationReservation,
    row: &QueryResult,
    key: &[u8],
) -> Result<Admission, Error> {
    let resource: String = row.try_get("", "resource").map_err(backend)?;
    let fingerprint: Vec<u8> = row.try_get("", "fingerprint").map_err(backend)?;
    if resource != request.session.as_str()
        || fingerprint.as_slice() != request.fingerprint.as_bytes()
    {
        return Ok(Admission::Conflict);
    }
    let phase: String = row.try_get("", "phase").map_err(backend)?;
    match phase.as_str() {
        "flight" => Ok(Admission::InFlight),
        "settled" => {
            let outcome: Vec<u8> = row.try_get("", "outcome").map_err(backend)?;
            Ok(Admission::Replayed {
                outcome: decode(&outcome)?,
            })
        }
        "uncertain" => {
            let interaction: Option<String> = row.try_get("", "interaction").map_err(backend)?;
            if !request.retry_with_stable_key || interaction.is_some() {
                return Ok(Admission::Indeterminate);
            }
            if !request.allow_effect {
                return Ok(Admission::EffectLimit);
            }
            let changed = tx
                .execute_raw(sql(
                    "UPDATE raep_journal_operations SET phase = 'flight'
                 WHERE operation = ? AND phase = 'uncertain' AND interaction IS NULL",
                    [key.into()],
                ))
                .await
                .map_err(backend)?;
            if changed.rows_affected() != 1 {
                return Err(mismatch());
            }
            Ok(Admission::Reserved)
        }
        _ => Err(mismatch()),
    }
}

async fn insert(
    tx: &DatabaseTransaction,
    request: &OperationReservation,
    key: Vec<u8>,
) -> Result<Admission, Error> {
    let session = request.session.as_str();
    let full = tx
        .query_one_raw(sql(
            "SELECT 1 FROM raep_journal_operations WHERE resource = ? LIMIT 1 OFFSET ?",
            [
                session.into(),
                i64::try_from(MAX_OPERATIONS - 1).map_err(backend)?.into(),
            ],
        ))
        .await
        .map_err(backend)?;
    if full.is_some() {
        return Err(Error::Capacity {
            max: MAX_OPERATIONS,
        });
    }
    let (prepared, contract, interaction) = match &request.intent {
        OperationIntent::Command => (None, None, None),
        OperationIntent::Invocation { contract } => (None, Some(encode(contract)?), None),
        OperationIntent::Submission { negotiated, input } => {
            (Some(encode(&(negotiated, input))?), None, None)
        }
        OperationIntent::RespondInteraction {
            interaction,
            answer,
        } => {
            let mut ledger = challenges(tx, session).await?;
            if let Err(denial) = ledger.claim(&request.key, interaction, answer, request.now_millis)
            {
                return Ok(Admission::InteractionDenied(denial));
            }
            save_challenges(tx, session, &ledger).await?;
            (None, None, Some(interaction.as_str()))
        }
    };
    let inserted = tx
        .execute_raw(sql(
            "INSERT INTO raep_journal_operations
         (operation, resource, fingerprint, phase, prepared, contract, interaction)
         VALUES (?, ?, ?, 'flight', ?, ?, ?)",
            [
                key.into(),
                session.into(),
                request.fingerprint.as_bytes().as_slice().into(),
                prepared.into(),
                contract.into(),
                interaction.into(),
            ],
        ))
        .await
        .map_err(backend)?;
    if inserted.rows_affected() != 1 {
        return Err(mismatch());
    }
    Ok(Admission::Reserved)
}

async fn challenges(tx: &DatabaseTransaction, session: &str) -> Result<InteractionLedger, Error> {
    let row = tx
        .query_one_raw(sql(
            "SELECT ledger FROM raep_journal_interactions WHERE resource = ?",
            [session.into()],
        ))
        .await
        .map_err(backend)?;
    let Some(row) = row else {
        return Ok(InteractionLedger::default());
    };
    let bytes: Vec<u8> = row.try_get("", "ledger").map_err(backend)?;
    decode(&bytes)
}

async fn save_challenges(
    tx: &DatabaseTransaction,
    session: &str,
    ledger: &InteractionLedger,
) -> Result<(), Error> {
    tx.execute_raw(sql(
        "INSERT INTO raep_journal_interactions (resource, ledger) VALUES (?, ?)
         ON CONFLICT(resource) DO UPDATE SET ledger = excluded.ledger",
        [session.into(), encode(ledger)?.into()],
    ))
    .await
    .map_err(backend)?;
    Ok(())
}

pub(super) async fn retire(tx: &DatabaseTransaction, session: &str) -> Result<(), Error> {
    for query in [
        "DELETE FROM raep_journal_operations WHERE resource = ?",
        "DELETE FROM raep_journal_interactions WHERE resource = ?",
    ] {
        tx.execute_raw(sql(query, [session.into()]))
            .await
            .map_err(backend)?;
    }
    Ok(())
}

#[path = "../../tests/unit/journal_operations.rs"]
mod tests;

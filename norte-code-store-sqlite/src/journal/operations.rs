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
mod recovery;
use codec::{decode, encode, key_bytes};

mod retention;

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
        if request.retention_millis != self.policy.retention_millis()? {
            return Err(Error::Integrity(
                "journal receipt retention mismatch".into(),
            ));
        }
        expire(&tx, request).await?;
        let key = key_bytes(&request.key)?;
        let existing = tx
            .query_one_raw(sql(
                "SELECT resource = ? AND fingerprint = ? AS bound, phase,
                CASE WHEN length(outcome) <= ? THEN outcome END AS outcome,
                interaction IS NOT NULL AS claimed
             FROM raep_journal_operations WHERE operation = ?",
                [
                    request.session.as_str().into(),
                    request.fingerprint.as_bytes().as_slice().into(),
                    i64::try_from(self.policy.value_bytes)
                        .map_err(backend)?
                        .into(),
                    key.as_slice().into(),
                ],
            ))
            .await
            .map_err(backend)?;
        let decision = if let Some(row) = existing {
            classify(&tx, request, &row, &key, self.mode).await?
        } else if request.allow_effect {
            self.mode
                .require_settled(&tx, request.session.as_str())
                .await?;
            insert(&tx, request, key, self.policy).await?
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
    mode: super::policy::RecoveryMode,
) -> Result<Admission, Error> {
    if !row.try_get::<bool>("", "bound").map_err(backend)? {
        return Ok(Admission::Conflict);
    }
    let phase: String = row.try_get("", "phase").map_err(backend)?;
    match phase.as_str() {
        "flight" => Ok(Admission::InFlight),
        "settled" => {
            let outcome = row
                .try_get::<Option<Vec<u8>>>("", "outcome")
                .map_err(backend)?
                .ok_or_else(mismatch)?;
            Ok(Admission::Replayed {
                outcome: decode(&outcome)?,
            })
        }
        "uncertain" => {
            let claimed: bool = row.try_get("", "claimed").map_err(backend)?;
            if !request.retry_with_stable_key || claimed {
                return Ok(Admission::Indeterminate);
            }
            if !request.allow_effect {
                return Ok(Admission::EffectLimit);
            }
            mode.require_settled(tx, request.session.as_str()).await?;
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
    policy: super::Policy,
) -> Result<Admission, Error> {
    let session = request.session.as_str();
    let full = tx
        .query_one_raw(sql(
            "SELECT 1 FROM raep_journal_operations WHERE resource = ? LIMIT 1 OFFSET ?",
            [
                session.into(),
                i64::try_from(policy.operations.checked_sub(1).ok_or_else(mismatch)?)
                    .map_err(backend)?
                    .into(),
            ],
        ))
        .await
        .map_err(backend)?;
    if full.is_some() {
        return Err(Error::Capacity {
            max: policy.operations,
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
    policy.index(tx, session).await?;
    Ok(Admission::Reserved)
}

async fn challenges(tx: &DatabaseTransaction, session: &str) -> Result<InteractionLedger, Error> {
    let row = tx
        .query_one_raw(sql(
            "SELECT CASE WHEN length(ledger) <=
               (SELECT value_bytes FROM raep_journal_format WHERE singleton=1) THEN ledger END AS ledger
             FROM raep_journal_interactions WHERE resource = ?",
            [session.into()],
        ))
        .await
        .map_err(backend)?;
    let Some(row) = row else {
        return Ok(InteractionLedger::default());
    };
    let bytes = row
        .try_get::<Option<Vec<u8>>>("", "ledger")
        .map_err(backend)?
        .ok_or_else(mismatch)?;
    decode(&bytes)
}

async fn save_challenges(
    tx: &DatabaseTransaction,
    session: &str,
    ledger: &InteractionLedger,
) -> Result<(), Error> {
    let changed = tx
        .execute_raw(sql(
            "INSERT INTO raep_journal_interactions (resource, ledger)
         SELECT ?1, ?2 FROM raep_journal_format WHERE singleton=1 AND length(?2)<=value_bytes
         ON CONFLICT(resource) DO UPDATE SET ledger = excluded.ledger",
            [session.into(), encode(ledger)?.into()],
        ))
        .await
        .map_err(backend)?;
    if changed.rows_affected() != 1 {
        return Err(Error::Integrity("oversized journal ledger".into()));
    }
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

#[cfg(test)]
#[path = "../../tests/unit/journal_operations.rs"]
mod tests;

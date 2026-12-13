//! Physical suffix of one session. Durable bytes include envelope, optional
//! key and cursor; a caller's replay budget counts encoded envelopes only.
//! Reading a short suffix never changes the persisted boundary.
use super::{ConnectionTrait, DatabaseTransaction, Error, backend, sql};
use crate::journal::{Policy, encoded, policy::length, unsigned};

struct Size {
    sequence: u64,
    envelope: usize,
    physical: usize,
}

fn invalid() -> Error {
    Error::Integrity("invalid journal retention metadata".into())
}

// Fetch bounded scalar metadata only. A missing oldest position is not
// ordinary byte eviction: the persisted count must agree with the suffix.
async fn sizes(
    tx: &DatabaseTransaction,
    session: &str,
    high_water: u64,
    policy: Policy,
) -> Result<Vec<Size>, Error> {
    let limit = policy.events.checked_add(1).ok_or_else(invalid)?;
    let rows = tx
        .query_all_raw(sql(
            "SELECT seq,length(envelope) AS envelope,ifnull(length(operation),0) AS key_size,
              ifnull(length(CAST(cursor AS BLOB)),0) AS cursor_size
         FROM raep_journal_entries WHERE resource = ? ORDER BY seq DESC LIMIT ?",
            [
                session.into(),
                i64::try_from(limit).map_err(backend)?.into(),
            ],
        ))
        .await
        .map_err(backend)?;
    if rows.len() > policy.events {
        return Err(invalid());
    }
    let mut expected = high_water;
    let mut bytes = 0usize;
    let mut tail = Vec::with_capacity(rows.len());
    for row in rows {
        let sequence = unsigned(&row, "seq")?;
        let envelope = length(&row, "envelope")?;
        let key = length(&row, "key_size")?;
        let cursor = length(&row, "cursor_size")?;
        if sequence != expected
            || envelope == 0
            || envelope.max(key).max(cursor) > policy.value_bytes
        {
            return Err(invalid());
        }
        expected = expected.checked_sub(1).ok_or_else(invalid)?;
        let physical = envelope
            .checked_add(key)
            .and_then(|n| n.checked_add(cursor))
            .ok_or_else(invalid)?;
        bytes = bytes.checked_add(physical).ok_or_else(invalid)?;
        tail.push(Size {
            sequence,
            envelope,
            physical,
        });
    }
    let record = tx
        .query_one_raw(sql(
            "SELECT entries, bytes FROM raep_journal_retention WHERE resource = ?",
            [session.into()],
        ))
        .await
        .map_err(backend)?;
    match record {
        None if high_water == 0 && tail.is_empty() => Ok(tail),
        Some(row)
            if !tail.is_empty()
                && bytes <= policy.replay_bytes
                && length(&row, "entries")? == tail.len()
                && length(&row, "bytes")? == bytes =>
        {
            Ok(tail)
        }
        _ => Err(invalid()),
    }
}

pub(super) async fn select_tail(
    tx: &DatabaseTransaction,
    session: &str,
    high_water: u64,
    policy: Policy,
    max_entries: usize,
    max_bytes: usize,
) -> Result<Vec<u64>, Error> {
    let mut positions = Vec::new();
    let mut remaining = max_bytes;
    for row in sizes(tx, session, high_water, policy)
        .await?
        .into_iter()
        .take(max_entries)
    {
        let Some(rest) = remaining.checked_sub(row.envelope) else {
            if positions.is_empty() {
                return Err(Error::RecoveryLimit { max: max_bytes });
            }
            break;
        };
        positions.push(row.sequence);
        remaining = rest;
    }
    positions.reverse();
    Ok(positions)
}

// Stage only the smallest necessary prefix eviction, in the append writer.
// Any subsequent insertion, checkpoint or high-water failure rolls it back.
pub(super) async fn make_room(
    tx: &DatabaseTransaction,
    session: &str,
    high_water: u64,
    policy: Policy,
    lengths: [usize; 3],
) -> Result<(), Error> {
    let mut bytes = 0usize;
    for len in lengths {
        if len > policy.value_bytes {
            return Err(Error::Capacity {
                max: policy.value_bytes,
            });
        }
        bytes = bytes.checked_add(len).ok_or_else(invalid)?;
    }
    if bytes > policy.replay_bytes {
        return Err(Error::Capacity {
            max: policy.replay_bytes,
        });
    }
    let tail = sizes(tx, session, high_water, policy).await?;
    let mut entries = 1usize;
    for row in tail {
        let sum = bytes.checked_add(row.physical).ok_or_else(invalid)?;
        if entries >= policy.events || sum > policy.replay_bytes {
            tx.execute_raw(sql(
                "DELETE FROM raep_journal_entries WHERE resource = ? AND seq <= ?",
                [session.into(), encoded(row.sequence)],
            ))
            .await
            .map_err(backend)?;
            break;
        }
        entries = entries.checked_add(1).ok_or_else(invalid)?;
        bytes = sum;
    }
    let changed = tx
        .execute_raw(sql(
            "INSERT INTO raep_journal_retention(resource,entries,bytes) VALUES(?,?,?)
         ON CONFLICT(resource) DO UPDATE SET entries=excluded.entries, bytes=excluded.bytes",
            [
                session.into(),
                i64::try_from(entries).map_err(backend)?.into(),
                i64::try_from(bytes).map_err(backend)?.into(),
            ],
        ))
        .await
        .map_err(backend)?;
    if changed.rows_affected() != 1 {
        return Err(invalid());
    }
    Ok(())
}

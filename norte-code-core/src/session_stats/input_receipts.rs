//! Host execution receipts scoped by the containing logical session. A saved
//! reservation is evidence of uncertainty, never a permit to re-run the input.
use serde::{Deserialize, Deserializer, Serialize, de};
use std::{fmt, num::NonZeroU64};
use uuid::{Uuid, Variant};

const CAPACITY: usize = 128;
const MAX_ID_BYTES: usize = 512;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    issuer: String,
    invocation: String,
    fingerprint: [u8; 32],
    execution: Uuid,
    state: State,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Reserved,
    Accepted(NonZeroU64),
}

/// A single-use capability held by the original writer, never restored from disk.
pub struct InputReservation(Receipt);

/// The result of checking one exact input against a candidate session row.
pub enum InputAdmission {
    /// Save and publish the reservation under the writer before any preflight.
    Reserved(InputReservation),
    /// A previous writer may have dispatched the input. Do not execute it.
    OutcomeUnknown,
    /// The host admitted the input. This is not proof of an execution outcome.
    Accepted {
        /// Original host execution identity.
        execution: Uuid,
        /// Original logical turn.
        turn: NonZeroU64,
    },
}

/// Failures that leave the candidate row unchanged.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum InputError {
    /// Either identity component was empty or exceeded its byte bound.
    #[error("invalid input identity")]
    InvalidIdentity,
    /// Same identity, different semantics.
    #[error("input fingerprint conflict")]
    Conflict,
    /// No room remains. Existing receipts are never evicted.
    #[error("input receipt capacity exhausted")]
    Capacity,
    /// An execution identity, reservation or turn does not match this row.
    #[error("invalid input reservation")]
    InvalidReservation,
}

/// At most 128 protected execution receipts. The caller owns serialization
/// of the whole read-modify-save-publish cycle for this logical session.
#[derive(Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct InputReceipts(Vec<Receipt>);

impl fmt::Debug for InputReceipts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InputReceipts")
            .field("count", &self.0.len())
            .finish_non_exhaustive()
    }
}

fn valid(id: &str) -> bool {
    (1..=MAX_ID_BYTES).contains(&id.len())
}

impl InputReceipts {
    /// An empty row carries no input identity across forks or imports.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn find(&self, issuer: &str, invocation: &str) -> Option<&Receipt> {
        self.0
            .iter()
            .find(|r| r.issuer == issuer && r.invocation == invocation)
    }

    /// Compare structural, byte-exact identities and canonical fingerprints.
    /// Only the first writer obtains a capability; a later lookup never does.
    ///
    /// # Errors
    /// Rejects invalid IDs, conflicting reuse, capacity or an execution ID collision.
    pub fn reserve(
        &mut self,
        issuer: &str,
        invocation: &str,
        fingerprint: [u8; 32],
    ) -> Result<InputAdmission, InputError> {
        if !valid(issuer) || !valid(invocation) {
            return Err(InputError::InvalidIdentity);
        }
        if let Some(row) = self.find(issuer, invocation) {
            if row.fingerprint != fingerprint {
                return Err(InputError::Conflict);
            }
            return Ok(match row.state {
                State::Reserved => InputAdmission::OutcomeUnknown,
                State::Accepted(turn) => InputAdmission::Accepted {
                    execution: row.execution,
                    turn,
                },
            });
        }
        if self.0.len() >= CAPACITY {
            return Err(InputError::Capacity);
        }
        let execution = Uuid::new_v4();
        if self.0.iter().any(|row| row.execution == execution) {
            return Err(InputError::InvalidReservation);
        }
        let row = Receipt {
            issuer: issuer.to_owned(),
            invocation: invocation.to_owned(),
            fingerprint,
            execution,
            state: State::Reserved,
        };
        self.0.push(row.clone());
        Ok(InputAdmission::Reserved(InputReservation(row)))
    }

    /// Bind the winning reservation to the pending turn. Persist both in the
    /// same directory save before exposing the execution ID.
    ///
    /// # Errors
    /// Rejects a foreign or stale reservation or an already-bound turn.
    pub fn accept(
        &mut self,
        reservation: InputReservation,
        turn: NonZeroU64,
    ) -> Result<Uuid, InputError> {
        if self.0.iter().any(|row| row.state == State::Accepted(turn)) {
            return Err(InputError::InvalidReservation);
        }
        let row = self
            .0
            .iter_mut()
            .find(|r| **r == reservation.0)
            .ok_or(InputError::InvalidReservation)?;
        *row = Receipt {
            state: State::Accepted(turn),
            ..reservation.0
        };
        Ok(row.execution)
    }
}

impl<'de> Deserialize<'de> for InputReceipts {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Receipts;
        impl<'de> de::Visitor<'de> for Receipts {
            type Value = InputReceipts;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("bounded, distinct input receipts")
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut rows = InputReceipts::default();
                while let Some(row) = seq.next_element::<Receipt>()? {
                    if rows.0.len() >= CAPACITY
                        || !valid(&row.issuer)
                        || !valid(&row.invocation)
                        || row.execution.get_variant() != Variant::RFC4122
                        || row.execution.get_version_num() != 4
                        || rows.find(&row.issuer, &row.invocation).is_some()
                        || rows.0.iter().any(|old| {
                            old.execution == row.execution
                                || (row.state != State::Reserved && row.state == old.state)
                        })
                    {
                        return Err(de::Error::custom("invalid session input receipts"));
                    }
                    rows.0.push(row);
                }
                Ok(rows)
            }
        }
        deserializer.deserialize_seq(Receipts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn winner(rows: &mut InputReceipts, issuer: &str, id: &str) -> InputReservation {
        let InputAdmission::Reserved(token) = rows.reserve(issuer, id, [1; 32]).unwrap() else {
            panic!("expected a new reservation")
        };
        token
    }

    #[test]
    fn only_the_winner_can_accept_and_replay_never_dispatches() {
        let mut rows = InputReceipts::default();
        let token = winner(&mut rows, "a:b", "c");
        let foreign = winner(&mut InputReceipts::default(), "a:b", "c");
        let turn = NonZeroU64::MIN;
        assert_eq!(
            rows.accept(foreign, turn),
            Err(InputError::InvalidReservation)
        );
        let other = winner(&mut rows, "a", "b:c");
        let execution = rows.accept(token, turn).unwrap();
        assert_eq!(
            rows.accept(other, turn),
            Err(InputError::InvalidReservation)
        );
        let bytes = serde_json::to_vec(&rows).unwrap();
        let mut rows: InputReceipts = serde_json::from_slice(&bytes).unwrap();
        assert!(matches!(
            rows.reserve("a", "b:c", [1; 32]),
            Ok(InputAdmission::OutcomeUnknown)
        ));
        assert!(matches!(
            rows.reserve("a:b", "c", [1; 32]),
            Ok(InputAdmission::Accepted { execution: id, turn: t }) if id == execution && t == turn
        ));
        for (issuer, id) in [("a:b", "c"), ("a", "b:c")] {
            assert!(matches!(
                rows.reserve(issuer, id, [0; 32]),
                Err(InputError::Conflict)
            ));
        }
    }

    #[test]
    fn full_rows_preserve_prior_receipts_and_reject_invalid_restoration() {
        let legacy: super::super::StoredStats = serde_json::from_str("{}").unwrap();
        let mut rows = legacy.input_receipts;
        assert!(rows.is_empty());
        let max = "a".repeat(MAX_ID_BYTES);
        for invalid in ["", &format!("{max}b")] {
            assert!(matches!(
                rows.reserve(invalid, "id", [1; 32]),
                Err(InputError::InvalidIdentity)
            ));
            assert!(matches!(
                rows.reserve("issuer", invalid, [1; 32]),
                Err(InputError::InvalidIdentity)
            ));
        }
        for n in 0..CAPACITY {
            winner(&mut rows, &max, &n.to_string());
        }
        assert!(matches!(
            rows.reserve(&max, "extra", [1; 32]),
            Err(InputError::Capacity)
        ));
        assert!(matches!(
            rows.reserve(&max, "0", [1; 32]),
            Ok(InputAdmission::OutcomeUnknown)
        ));
        let invalid = |entries: &[Receipt]| {
            assert!(
                serde_json::from_slice::<InputReceipts>(&serde_json::to_vec(entries).unwrap())
                    .is_err()
            );
        };
        let mut other = winner(&mut InputReceipts::default(), "owner", "id").0;
        rows.0.push(other.clone());
        invalid(&rows.0);
        let mut original = other.clone();
        other.invocation = "different".into();
        invalid(&[original.clone(), other.clone()]);
        other.execution = Uuid::new_v4();
        other.state = State::Accepted(NonZeroU64::MIN);
        original.state = other.state;
        invalid(&[original.clone(), other.clone()]);
        other.state = State::Reserved;
        other.invocation.clone_from(&original.invocation);
        invalid(&[original.clone(), other.clone()]);
        other.invocation.clear();
        invalid(&[other]);
        invalid(&[Receipt {
            execution: Uuid::nil(),
            ..original
        }]);
    }
}

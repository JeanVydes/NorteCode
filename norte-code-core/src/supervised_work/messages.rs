//! Operation identities are stored beside, never embedded into, a user message.
use super::{CAPACITY, Digest};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Backwards-readable FIFO entry; legacy strings remain ordinary, unkeyed deliveries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum QueuedMessage {
    /// Preserved v9 payload that may already have executed. Never eligible to dequeue.
    Quarantined {
        /// Original bytes retained in their original queue position, not a new admission.
        unverified_legacy: String,
    },
    /// Existing legacy FIFO entry.
    Plain(String),
    /// Supervised admission identity bound to this one child's FIFO.
    Identified {
        /// Scoped idempotency key.
        id: String,
        /// The actual user input.
        text: String,
    },
}
impl QueuedMessage {
    /// Exact bytes to submit; routing data never reaches the model.
    #[must_use]
    pub fn text(&self) -> &str {
        match self {
            Self::Plain(text)
            | Self::Identified { text, .. }
            | Self::Quarantined {
                unverified_legacy: text,
            } => text,
        }
    }
    /// Private receipt key, absent on untagged entries.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Plain(_) | Self::Quarantined { .. } => None,
            Self::Identified { id, .. } => Some(id),
        }
    }
    /// An operator must reconcile this v9 slot before later entries can be delivered.
    #[must_use]
    pub fn is_quarantined(&self) -> bool {
        matches!(self, Self::Quarantined { .. })
    }
    /// Consume just the user input.
    #[must_use]
    pub fn into_text(self) -> String {
        match self {
            Self::Plain(text)
            | Self::Identified { text, .. }
            | Self::Quarantined {
                unverified_legacy: text,
            } => text,
        }
    }
}
impl From<String> for QueuedMessage {
    fn from(text: String) -> Self {
        Self::Plain(text)
    }
}
/// The accepted FIFO entry, dispatch reservation, or acknowledged successful completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryPhase {
    /// Durable admission, not yet dispatched.
    Queued,
    /// Removed from the durable FIFO before any child effect.
    Dispatching,
    /// The supervisor saw the child's committed successful outcome.
    Settled,
    /// No proof of completion; never execute again automatically.
    Indeterminate,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum Receipt {
    Known {
        fingerprint: Digest,
        phase: DeliveryPhase,
    },
    Legacy(Digest),
}
type Entries = BTreeMap<String, Receipt>;
/// A bounded non-evicting index in the same stored row as the FIFO.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Entries")]
pub struct MessageReceipts(Entries);
impl TryFrom<Entries> for MessageReceipts {
    type Error = &'static str;
    fn try_from(rows: Entries) -> Result<Self, Self::Error> {
        if rows.len() > CAPACITY || rows.keys().any(|k| k.is_empty() || k.len() > 64) {
            return Err("invalid child-message receipts");
        }
        Ok(Self(rows))
    }
}
impl MessageReceipts {
    /// No admissions yet.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// Read a receipt. A legacy digest never proves what happened to the delivery.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<(&Digest, DeliveryPhase)> {
        match self.0.get(id)? {
            Receipt::Known { fingerprint, phase } => Some((fingerprint, *phase)),
            Receipt::Legacy(digest) => Some((digest, DeliveryPhase::Indeterminate)),
        }
    }
    /// Insert one immutable claim with bounded capacity.
    pub fn insert(&mut self, id: &str, fingerprint: Digest) -> bool {
        if self.0.len() >= CAPACITY || self.0.contains_key(id) {
            return false;
        }
        self.0.insert(
            id.to_owned(),
            Receipt::Known {
                fingerprint,
                phase: DeliveryPhase::Queued,
            },
        );
        true
    }
    /// Compare and transition one receipt; never restart a settled or ambiguous operation.
    pub fn advance(&mut self, id: &str, from: DeliveryPhase, to: DeliveryPhase) -> bool {
        let Some(Receipt::Known { phase, .. }) = self.0.get_mut(id) else {
            return false;
        };
        if *phase != from {
            return false;
        }
        *phase = to;
        true
    }
    /// A process cannot vouch for an old worker. Dropped/cleared queued IDs also lack a receipt.
    pub fn recover(&mut self, pending: &mut Vec<QueuedMessage>) {
        // A v9 digest-only receipt has no execution disposition. Exact bytes can rule an
        // association out, never prove that one candidate was executed. Preserve *all* matches.
        let legacy: Vec<_> = self
            .0
            .values()
            .filter_map(|r| match r {
                Receipt::Legacy(hash) => Some(hash),
                Receipt::Known { .. } => None,
            })
            .collect();
        if !legacy.is_empty() {
            for entry in pending.iter_mut() {
                if let QueuedMessage::Plain(text) = entry
                    && let Some(raw) = text.strip_prefix("Message from delegator:\n")
                    && legacy.contains(&&Digest::of(raw.as_bytes()))
                {
                    *entry = QueuedMessage::Quarantined {
                        unverified_legacy: std::mem::take(text),
                    };
                }
            }
        }
        for (id, receipt) in &mut self.0 {
            if let Receipt::Known { phase, .. } = receipt
                && (*phase == DeliveryPhase::Dispatching
                    || (*phase == DeliveryPhase::Queued
                        && !pending.iter().any(|m| m.id() == Some(id.as_str()))))
            {
                *phase = DeliveryPhase::Indeterminate;
            }
        }
        // Fail closed if a receipt and queue disagree. Do not match by text.
        pending.retain(|m| {
            m.id().is_none_or(|id| {
                self.get(id)
                    .is_some_and(|(_, phase)| phase == DeliveryPhase::Queued)
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delivery(id: &str) -> QueuedMessage {
        QueuedMessage::Identified {
            id: id.into(),
            text: "identical text".into(),
        }
    }

    #[test]
    fn recovery_uses_operation_identity_not_text_or_guesswork() {
        let mut receipts = MessageReceipts::default();
        let fingerprint = Digest::of(b"identical text");
        for id in ["waiting", "removed", "in_flight", "completed"] {
            assert!(receipts.insert(id, fingerprint.clone()));
        }
        for id in ["in_flight", "completed"] {
            assert!(receipts.advance(id, DeliveryPhase::Queued, DeliveryPhase::Dispatching));
        }
        assert!(receipts.advance(
            "completed",
            DeliveryPhase::Dispatching,
            DeliveryPhase::Settled
        ));
        let mut pending = vec![
            delivery("waiting"),
            delivery("in_flight"),
            delivery("completed"),
        ];
        let encoded = serde_json::to_vec(&receipts).unwrap();
        let mut restored: MessageReceipts = serde_json::from_slice(&encoded).unwrap();
        restored.recover(&mut pending);
        assert_eq!(pending, vec![delivery("waiting")]);
        for (id, expected) in [
            ("waiting", DeliveryPhase::Queued),
            ("removed", DeliveryPhase::Indeterminate),
            ("in_flight", DeliveryPhase::Indeterminate),
            ("completed", DeliveryPhase::Settled),
        ] {
            assert_eq!(restored.get(id), Some((&fingerprint, expected)));
        }
    }

    #[test]
    fn quarantine_preserves_only_possible_legacy_matches_in_original_order() {
        let old = "Message from delegator:\nfirst";
        let other = "Message from delegator:\nother";
        let plain = || {
            vec![
                old.to_owned().into(),
                other.to_owned().into(),
                old.to_owned().into(),
            ]
        };
        let mut healthy = plain();
        MessageReceipts::default().recover(&mut healthy);
        assert_eq!(healthy, plain());
        let rows = serde_json::to_vec(&BTreeMap::from([("v9", Digest::of(b"first"))])).unwrap();
        let mut receipts: MessageReceipts = serde_json::from_slice(&rows).unwrap();
        receipts.recover(&mut healthy);
        assert_eq!(
            healthy.iter().map(QueuedMessage::text).collect::<Vec<_>>(),
            [old, other, old]
        );
        assert_eq!(
            healthy
                .iter()
                .map(QueuedMessage::is_quarantined)
                .collect::<Vec<_>>(),
            [true, false, true]
        );
        let mut reopened: Vec<QueuedMessage> =
            serde_json::from_slice(&serde_json::to_vec(&healthy).unwrap()).unwrap();
        receipts.recover(&mut reopened);
        assert_eq!(reopened, healthy);
    }
    #[test]
    fn old_digest_does_not_certify_an_outcome_or_authorize_a_resend() {
        let digest = Digest::of(b"one old operation");
        let data = serde_json::to_vec(&BTreeMap::from([("old", digest.clone())])).unwrap();
        let receipts: MessageReceipts = serde_json::from_slice(&data).unwrap();
        assert_eq!(
            receipts.get("old"),
            Some((&digest, DeliveryPhase::Indeterminate))
        );
    }
}

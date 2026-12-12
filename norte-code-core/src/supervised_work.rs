//! Protected idempotency receipts for work in one logical parent session.
//! These receipts belong to the supervisor, not the extension's writable state.
use norte::{CallId, Digest};
use norte_code_wire::{JobState, PluginId, SessionKey};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

type Entries = BTreeMap<PluginId, BTreeMap<String, WorkRecord>>;
const CAPACITY: usize = 128;

/// A persisted restriction is never an execution credential.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionCeiling {
    /// A fixed operator session cannot resume once its in-memory permission is gone.
    FixedText,
}

/// Protected record. Only the spec fingerprint is retained, not the prompt.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkRecord {
    /// Pending operator recipe. This is a fact, never a pointer to an authority.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waiting_recipe: bool,
    /// Immutable commitment to the profile, task and requested delivery.
    pub fingerprint: Digest,
    /// Random host identity; numeric job labels are not stable across restart.
    pub call: CallId,
    /// Written when the supervising executor settles durably.
    pub terminal: Option<(JobState, Option<SessionKey>)>,
    /// Successful answer at settlement, independent of later changes to child history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<norte_code_wire::plugin_state::WorkOutput>,
}

/// Bounded collection for one logical parent. Forks and imports start with empty authority.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Entries")]
pub struct WorkLedger(Entries);

impl TryFrom<Entries> for WorkLedger {
    type Error = &'static str;
    fn try_from(entries: Entries) -> Result<Self, Self::Error> {
        let mut calls = BTreeSet::new();
        if entries.len() > CAPACITY
            || entries.values().any(|rows| {
                rows.is_empty()
                    || rows.iter().any(|(k, r)| {
                        k.is_empty()
                            || k.len() > 64
                            || !calls.insert(r.call)
                            || calls.len() > CAPACITY
                            || (r.waiting_recipe && r.terminal.is_some())
                            || matches!(r.terminal, Some((JobState::Running, _)))
                            || (r.output.is_some()
                                && !matches!(r.terminal, Some((JobState::Completed, Some(_)))))
                    })
            })
        {
            return Err("invalid supervised work ledger");
        }
        Ok(Self(entries))
    }
}
impl WorkLedger {
    /// Omit the untouched ledger from legacy row serialization.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// Read a single owner's protected receipt.
    #[must_use]
    pub fn get(&self, owner: &PluginId, key: &str) -> Option<&WorkRecord> {
        self.0.get(owner)?.get(key)
    }
    /// Enumerate only this owner's claims in stable key order, strictly after the cursor.
    pub fn keys_after<'a>(
        &'a self,
        owner: &PluginId,
        after: Option<&str>,
    ) -> impl Iterator<Item = &'a str> {
        use std::ops::Bound::{Excluded, Unbounded};
        self.0.get(owner).into_iter().flat_map(move |rows| {
            rows.range::<str, _>((after.map_or(Unbounded, Excluded), Unbounded))
                .map(|(key, _)| key.as_str())
        })
    }
    /// Insert a new immutable claim; do not evict old keys and accidentally execute them twice.
    #[must_use]
    pub fn insert(&mut self, owner: PluginId, key: String, claim: WorkRecord) -> bool {
        if self.get(&owner, &key).is_some()
            || self.0.values().map(BTreeMap::len).sum::<usize>() >= CAPACITY
        {
            return false;
        }
        self.0.entry(owner).or_default().insert(key, claim);
        true
    }
    /// The only legal pre-dispatch transition, protected by the parent writer.
    pub fn claim_waiting(&mut self, owner: &PluginId, key: &str, call: CallId) -> bool {
        let Some(row) = self.0.get_mut(owner).and_then(|rows| rows.get_mut(key)) else {
            return false;
        };
        if !row.waiting_recipe || row.call != call || row.terminal.is_some() {
            return false;
        }
        row.waiting_recipe = false;
        true
    }
    /// Record the first outcome for this exact call, never a later worker or an active state.
    pub fn finish(
        &mut self,
        owner: &PluginId,
        key: &str,
        call: CallId,
        state: JobState,
        child: Option<SessionKey>,
        output: Option<norte_code_wire::plugin_state::WorkOutput>,
    ) -> bool {
        let Some(row) = self.0.get_mut(owner).and_then(|rows| rows.get_mut(key)) else {
            return false;
        };
        if row.call != call || row.terminal.is_some() || state == JobState::Running {
            return false;
        }
        row.waiting_recipe = false;
        row.output = output.filter(|_| state == JobState::Completed && child.is_some());
        row.terminal = Some((state, child));
        true
    }
}

mod messages;
pub use messages::{DeliveryPhase, MessageReceipts, QueuedMessage};

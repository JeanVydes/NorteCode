//! Private, bounded extension namespaces belonging to one logical session row.
//! Forks and imports start empty; a graph rebind does not change the logical owner.
use norte_code_wire::{
    PluginId,
    plugin_state::{StateSnapshot, StateValue},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_NAMESPACES: usize = 16;
const SESSION_BYTES: usize = 128 * 1024;

type Entries = BTreeMap<PluginId, StateSnapshot>;

/// Stored inline so the directory transaction, rollback and session deletion cover the state.
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Entries")]
pub struct ExtensionState(Entries);

impl TryFrom<Entries> for ExtensionState {
    type Error = &'static str;

    fn try_from(entries: Entries) -> Result<Self, Self::Error> {
        if entries.len() > MAX_NAMESPACES
            || entries
                .values()
                .any(|v| v.revision == 0 || v.value.is_none())
        {
            return Err("invalid saved extension namespace");
        }
        let state = Self(entries);
        if state.bytes_without(None) > SESSION_BYTES {
            return Err("saved extension state exceeds its quota");
        }
        Ok(state)
    }
}

/// A proposal that could not update a namespace. Neither case changes the saved revision.
pub enum RejectedState {
    /// The caller did not base its write on this revision.
    Conflict(u64),
    /// A namespace, session or revision limit was reached.
    Limit,
}

impl ExtensionState {
    /// An untouched row serializes just like a legacy row with no state.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Reads just the selected owner's value.
    #[must_use]
    pub fn read(&self, owner: &PluginId) -> StateSnapshot {
        self.0.get(owner).cloned().unwrap_or_default()
    }

    fn bytes_without(&self, except: Option<&PluginId>) -> usize {
        self.0
            .iter()
            .filter(|(id, _)| Some(*id) != except)
            .filter_map(|(_, entry)| entry.value.as_ref())
            .fold(0, |n, v| n.saturating_add(v.bytes().len()))
    }

    /// Applies a compare-and-set to a *candidate* row. Persist it before exposing it to readers.
    ///
    /// # Errors
    /// Rejects a stale revision or a namespace/byte limit, without changing this row.
    pub fn replace(
        &mut self,
        owner: &PluginId,
        expected: u64,
        value: StateValue,
    ) -> Result<StateSnapshot, RejectedState> {
        let existing = self.0.get(owner);
        let current = existing.map_or(0, |v| v.revision);
        if expected != current {
            return Err(RejectedState::Conflict(current));
        }
        if (existing.is_none() && self.0.len() >= MAX_NAMESPACES)
            || self
                .bytes_without(Some(owner))
                .saturating_add(value.bytes().len())
                > SESSION_BYTES
        {
            return Err(RejectedState::Limit);
        }
        let revision = current.checked_add(1).ok_or(RejectedState::Limit)?;
        let result = StateSnapshot {
            revision,
            value: Some(value),
        };
        self.0.insert(owner.clone(), result.clone());
        Ok(result)
    }
}

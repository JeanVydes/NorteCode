//! Bounds on agent delegation.

use serde::{Deserialize, Serialize};

use super::ConfigError;
use super::loading::invalid;

/// Default maximum nesting of child sessions.
pub const DEFAULT_MAX_DELEGATION_DEPTH: usize = 3;
/// Default number of child sessions that may run at once.
pub const DEFAULT_MAX_CONCURRENT_DELEGATES: usize = 3;
/// Default number of parent messages held for a running child.
pub const DEFAULT_MAX_HELD_DELEGATOR_MESSAGES: usize = 20;
/// Default idle lifetime of a child session before it is archived.
pub const DEFAULT_CHILD_IDLE_TTL_S: u64 = 48 * 60 * 60;

/// How much delegation one turn may start and keep.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct DelegationConfig {
    /// How deep a chain of child sessions may go.
    #[schemars(range(min = 1, max = 8))]
    pub max_depth: usize,
    /// Direct children that may run concurrently for one parent. Set `delegates: []` to disable delegation; omit this bound to keep its positive default.
    #[schemars(range(min = 1, max = 64))]
    pub max_concurrent: usize,
    /// How many parent messages are replayed when a child finishes.
    #[schemars(range(min = 1, max = 1000))]
    pub max_held_messages: usize,
    /// Idle time after a child's last completed interaction before archiving it.
    #[schemars(range(min = 60, max = 31_536_000))]
    pub child_idle_ttl_s: u64,
}

impl Default for DelegationConfig {
    fn default() -> Self {
        Self {
            max_depth: DEFAULT_MAX_DELEGATION_DEPTH,
            max_concurrent: DEFAULT_MAX_CONCURRENT_DELEGATES,
            max_held_messages: DEFAULT_MAX_HELD_DELEGATOR_MESSAGES,
            child_idle_ttl_s: DEFAULT_CHILD_IDLE_TTL_S,
        }
    }
}

impl DelegationConfig {
    /// Validates the delegation bounds.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Invalid`] naming the first offending field.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if !(1..=8).contains(&self.max_depth) {
            return Err(invalid("delegation.max_depth", "must be between 1 and 8"));
        }
        if !(1..=64).contains(&self.max_concurrent) {
            return Err(invalid(
                "delegation.max_concurrent",
                "must be between 1 and 64; to disable delegation, set delegates to [] and omit max_concurrent",
            ));
        }
        if !(1..=1_000).contains(&self.max_held_messages) {
            return Err(invalid(
                "delegation.max_held_messages",
                "must be between 1 and 1000",
            ));
        }
        if !(60..=31_536_000).contains(&self.child_idle_ttl_s) {
            return Err(invalid(
                "delegation.child_idle_ttl_s",
                "must be between 60 and 31536000 seconds",
            ));
        }
        Ok(())
    }
}

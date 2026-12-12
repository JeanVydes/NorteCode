//! A plugin-owned value stored under a host-selected logical session and namespace.

use serde::{Deserialize, Serialize};

/// Largest encoded application value the state port accepts, in bytes.
pub const MAX_PLUGIN_STATE_BYTES: usize = 32 * 1024;

/// The value exceeds the per-namespace byte quota.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StateValueError;

impl std::fmt::Display for StateValueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("plugin state exceeds its byte limit")
    }
}

impl std::error::Error for StateValueError {}

/// A plugin controls the schema of its bytes, not the storage revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateValue {
    schema: u32,
    #[serde(deserialize_with = "bounded_bytes")]
    bytes: Vec<u8>,
}

fn bounded_bytes<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<Vec<u8>, D::Error> {
    let bytes = Vec::<u8>::deserialize(decoder)?;
    validate(&bytes).map_err(serde::de::Error::custom)?;
    Ok(bytes)
}

fn validate(bytes: &[u8]) -> Result<(), StateValueError> {
    if bytes.len() > MAX_PLUGIN_STATE_BYTES {
        Err(StateValueError)
    } else {
        Ok(())
    }
}

impl StateValue {
    /// Wrap a version of the plugin's application format and its payload.
    ///
    /// # Errors
    /// Returns an error if the payload exceeds the namespace quota.
    pub fn new(schema: u32, bytes: Vec<u8>) -> Result<Self, StateValueError> {
        validate(&bytes)?;
        Ok(Self { schema, bytes })
    }

    /// The schema revision selected by the owner, independent of CAS.
    #[must_use]
    pub const fn schema(&self) -> u32 {
        self.schema
    }

    /// The application payload.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Read result. A missing value is a successful read at revision zero, not a missing grant.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateSnapshot {
    /// The revision assigned by the host, never by the plugin.
    pub revision: u64,
    /// `None` when the namespace has not yet been written.
    pub value: Option<StateValue>,
}

/// Immutable, separately authorized output of one successful supervised child. This is not
/// its current history, live log, tool output or a selector for another session.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkOutput {
    #[serde(deserialize_with = "bounded_result")]
    text: String,
    truncated: bool,
}
const MAX_RESULT_BYTES: usize = 1024;
fn bounded_result<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let text = String::deserialize(d)?;
    if text.len() > MAX_RESULT_BYTES {
        return Err(serde::de::Error::custom(
            "supervised output exceeds its bound",
        ));
    }
    Ok(text)
}
impl WorkOutput {
    /// Capture a bounded UTF-8 prefix. Never slices a character or implies the prefix is complete.
    #[must_use]
    pub fn capture(value: &str) -> Self {
        let end = value.floor_char_boundary(MAX_RESULT_BYTES.min(value.len()));
        Self {
            text: value[..end].to_owned(),
            truncated: end < value.len(),
        }
    }
    /// Original UTF-8 text or its truthful prefix.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }
    /// True if only a prefix of the original answer is retained.
    #[must_use]
    pub const fn truncated(&self) -> bool {
        self.truncated
    }
}

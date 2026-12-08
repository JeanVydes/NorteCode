//! Where an imported session came from.

use serde::{Deserialize, Serialize};

/// Provenance of a session that was imported from a bundle.
///
/// It is stored with the session and travels in the session-state payload, so
/// it is one shape with a `Serialize` and a `Deserialize` on both sides instead
/// of a JSON value the reader has to guess at.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ImportedFrom {
    /// The server that exported the bundle, as it described itself.
    pub exporter: Option<Exporter>,
    /// The session the history was exported from.
    pub session_id: String,
    /// When the bundle was exported, in Unix milliseconds.
    pub exported_at: u64,
}

/// The server that wrote a bundle.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Exporter {
    /// Its version string.
    pub server: String,
}

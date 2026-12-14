//! A model switch accepted while a session was busy.

use serde::{Deserialize, Serialize};

/// The model a session will move to at its next idle boundary.
///
/// The provider and the model travel together: a model id may carry slashes
/// of its own, so the pair is never stored as one string to be taken apart
/// again, and neither half means anything without the other.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PendingModel {
    /// The provider that serves the model.
    pub provider: String,
    /// The model id.
    pub model: String,
}

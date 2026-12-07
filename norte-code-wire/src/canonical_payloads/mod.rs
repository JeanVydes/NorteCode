//! Canonical RAEP event payload shapes shared by host and clients.

mod catalog;
mod child;
mod extended;
mod plugin;
mod session;
mod turn;

pub use catalog::*;
pub use child::*;
pub use extended::*;
pub use plugin::*;
pub use session::*;
pub use turn::*;

use serde::{Deserialize, Serialize};

/// A canonical event tag and its typed payload serialized as one flat object.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CanonicalEventPayload<T> {
    /// The event discriminator.
    #[serde(flatten)]
    pub event: crate::CanonicalEvent,
    /// The event's typed body.
    #[serde(flatten)]
    pub payload: T,
}

//! One turn, from admission to its last event: what it carries, what it
//! streams, what it replays and what it records.
//!
//! The turn is one domain even though it is many files: starting it takes the
//! session's admission, running it walks the engine, and each event is mapped
//! and settled on the way out. They share the `TurnContext` and the stats it
//! carries, so they are modules of this domain rather than of the service.

pub(crate) mod context;
pub(crate) mod events;
mod finish;
pub(crate) mod history;
pub(crate) mod media;
pub(super) mod observations;
pub(crate) mod parts;
mod run;
mod start;
mod telemetry;

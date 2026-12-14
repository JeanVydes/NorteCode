//! The in-memory adapter for Norte Code's persistence ports.
//!
//! Nothing here survives the process: it is for tests, and for a host that
//! was asked to keep its state in memory. It does not provide durable session
//! creation receipts or a protocol journal.

mod directory;
mod store;

pub use directory::InMemoryDirectory;
pub use store::InMemoryStore;

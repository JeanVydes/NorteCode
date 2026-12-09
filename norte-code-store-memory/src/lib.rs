//! The in-memory adapter for Norte Code's persistence ports.
//!
//! Nothing here survives the process: it is for tests, and for a host that
//! was asked to keep its state in memory. It implements the same ports as the
//! durable adapters, so a consumer never learns which one it was given.

mod directory;
mod replay;
mod store;

pub use directory::InMemoryDirectory;
pub use replay::MemoryReplayJournal;
pub use store::InMemoryStore;

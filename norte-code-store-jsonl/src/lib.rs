//! The JSON Lines adapter for Norte Code's persistence ports.
//!
//! Every row is one line of JSON in a file a person can read: one file per
//! session, and one ledger per kind of row that is not about one session. A
//! write is an append under a lock, and a read replays the file, so the last
//! line for an id is the one that counts and two writers never lose each
//! other's rows. File-level persistence does not provide atomic session
//! creation and ownership, or a durable protocol journal.

mod blobs;
mod directory;
mod graph;
mod uploads;

#[cfg(test)]
#[path = "../tests/unit/graph.rs"]
mod graph_tests;

pub use blobs::JsonlBlobStore;
pub use directory::JsonlDirectory;
pub use graph::JsonlStore;
pub use uploads::JsonlUploadIndex;

#[cfg(test)]
#[path = "../tests/unit/uploads.rs"]
mod uploads_tests;

#[cfg(test)]
#[path = "../tests/unit/blobs.rs"]
mod blobs_tests;

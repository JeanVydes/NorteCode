//! The JSON Lines adapter for Norte Code's persistence ports.
//!
//! Every row is one line of JSON in a file a person can read: one file per
//! session, and one ledger per kind of row that is not about one session. A
//! write goes through a temporary file and a rename, so a reader never sees a
//! half-written file.

mod directory;

pub use directory::JsonlDirectory;

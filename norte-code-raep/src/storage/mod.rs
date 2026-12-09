//! Where the service keeps its state.

mod open;

pub use open::{Storage, data_root, open};

use std::fmt;
use std::str::FromStr;

/// The persistence backend the server was asked for.
///
/// Each one is an adapter for the same ports: the service is handed
/// `Store`, `BlobStore`, `SessionDirectory`, `ReplayJournal` and `UploadIndex`
/// and never learns which backend answered them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Backend {
    /// Everything in the process, gone on exit.
    Memory,
    /// One `SQLite` database file, with the session graph, blobs, telemetry,
    /// replay and upload index in it.
    #[default]
    Sqlite,
    /// JSON Lines files: one per session, plus the telemetry ledgers.
    Jsonl,
}

impl Backend {
    /// Every backend, in the order the CLI lists them.
    pub const ALL: &[Self] = &[Self::Memory, Self::Sqlite, Self::Jsonl];

    /// The word a person types.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Sqlite => "sqlite",
            Self::Jsonl => "jsonl",
        }
    }

    /// Whether this backend writes anything to disk.
    #[must_use]
    pub fn is_durable(self) -> bool {
        match self {
            Self::Memory => false,
            Self::Sqlite | Self::Jsonl => true,
        }
    }
}

impl fmt::Display for Backend {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for Backend {
    type Err = UnknownBackend;

    fn from_str(word: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .iter()
            .copied()
            .find(|backend| backend.as_str() == word)
            .ok_or_else(|| UnknownBackend(word.to_owned()))
    }
}

/// A backend word this build does not know.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnknownBackend(String);

impl fmt::Display for UnknownBackend {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = Backend::ALL
            .iter()
            .map(|backend| backend.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        write!(
            formatter,
            "`{}` is not a backend; the backends are: {names}",
            self.0
        )
    }
}

impl std::error::Error for UnknownBackend {}

#[cfg(test)]
#[path = "../../tests/unit/storage.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/unit/store_conformance.rs"]
mod conformance;

#[cfg(test)]
#[path = "../../tests/unit/store_conformance_runs.rs"]
mod conformance_runs;

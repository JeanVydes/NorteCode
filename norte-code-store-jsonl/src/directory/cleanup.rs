//! Recovery of directory operations that update more than one JSON Lines file.
//!
//! Only one writer runs under the directory lock. A synced intent is installed
//! before any rows are changed and removed last. After an interrupted delete,
//! the next port operation completes that intent before observing any rows.
//! This guarantee covers this directory instance and process restarts, not two
//! independent processes opening the same JSON Lines root.
use super::effects::EffectRow;
use super::{COSTS, EFFECTS, Files, REQUESTS, SESSIONS, decode, write_atomic};
use norte::{Error, Result};
use norte_code_core::{costs::CostRecord, directory::StoredSession, request_record::RequestRecord};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(super) enum Cleanup {
    Delete(String),
    Clear,
}

const INTENT: &str = "directory-cleanup.json";

impl Files {
    pub(super) fn cleanup(&self, intent: &Cleanup) -> Result<()> {
        let path = self.root.join(INTENT);
        let bytes = serde_json::to_vec(intent).map_err(|error| Error::Other(error.to_string()))?;
        write_atomic(&path, &bytes)?;
        self.finish_cleanup(intent)
    }

    pub(super) fn recover(&self) -> Result<()> {
        let path = self.root.join(INTENT);
        match std::fs::read_to_string(path) {
            Ok(text) => self.finish_cleanup(&decode(&text, "cleanup intent")?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(Error::Other(format!("jsonl cleanup: {e}"))),
        }
    }

    fn finish_cleanup(&self, intent: &Cleanup) -> Result<()> {
        match intent {
            Cleanup::Delete(key) => self.remove_session(key)?,
            Cleanup::Clear => self.clear_directory()?,
        }
        std::fs::remove_file(self.root.join(INTENT))
            .map_err(|error| Error::Other(format!("jsonl cleanup: {error}")))
    }

    fn remove_session(&self, key: &str) -> Result<()> {
        let path = self.session_path(key);
        let session = match std::fs::read_to_string(&path) {
            Ok(text) => Some(decode::<StoredSession>(&text, "session")?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(Error::Other(format!("jsonl session: {error}"))),
        };
        let costs: Vec<CostRecord> = self
            .read_ledger::<CostRecord>(COSTS, |row| format!("{}#{}", row.session, row.index))?
            .into_iter()
            .filter(|record| record.session != key)
            .collect();
        let requests: Vec<RequestRecord> = self
            .read_ledger::<RequestRecord>(REQUESTS, |row| row.id.clone())?
            .into_iter()
            .filter(|record| record.session != key)
            .collect();
        let effects = self.read_ledger::<EffectRow>(EFFECTS, EffectRow::key)?;
        let kept: Vec<_> = effects
            .into_iter()
            .filter(|row| session.as_ref().is_none_or(|s| s.norte != row.session))
            .collect();
        self.write_ledger(COSTS, &costs)?;
        self.write_ledger(REQUESTS, &requests)?;
        self.write_ledger(EFFECTS, &kept)?;
        if session.is_some() {
            std::fs::remove_file(path)
                .map_err(|error| Error::Other(format!("jsonl delete: {error}")))?;
        }
        Ok(())
    }

    fn clear_directory(&self) -> Result<()> {
        let sessions = self.root.join(SESSIONS);
        match std::fs::read_dir(&sessions) {
            Ok(entries) => {
                for entry in entries {
                    let entry =
                        entry.map_err(|error| Error::Other(format!("jsonl sessions: {error}")))?;
                    std::fs::remove_file(entry.path())
                        .map_err(|error| Error::Other(format!("jsonl delete: {error}")))?;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::Other(format!("jsonl sessions: {error}"))),
        }
        for name in [COSTS, REQUESTS, EFFECTS] {
            match std::fs::remove_file(self.ledger_path(name)) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(Error::Other(format!("jsonl clear: {error}"))),
            }
        }
        Ok(())
    }
}

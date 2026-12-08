//! A [`SessionDirectory`] that keeps each session in JSON Lines files.
//!
//! One file per session holds its stored record, and three more hold the ledgers
//! that are not about one session: costs, requests and the effect journal.
//! Every write rewrites only the file it belongs to, and every read loads it
//! back, so the process can be restarted without losing state and a person can
//! read the files.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use norte::{CallId, Error, Result, SessionId};
use norte_code_protocol::costs::CostRecord;
use norte_code_protocol::directory::{PendingEffect, SessionDirectory, StoredSession};
use norte_code_protocol::request_record::RequestRecord;
use norte_code_wire::Phase;

use norte_code_protocol::request_query_memory::{compare, keeps};

/// A directory backed by JSON Lines files under one root.
#[derive(Debug)]
pub struct JsonlDirectory {
    root: PathBuf,
}

/// The files the directory keeps, one per kind of row.
const SESSIONS: &str = "sessions";
const COSTS: &str = "costs";
const REQUESTS: &str = "requests";
const EFFECTS: &str = "effects";

impl JsonlDirectory {
    /// Opens the directory at `root`, creating it when it does not exist.
    ///
    /// # Errors
    ///
    /// Returns an error when the directory cannot be created.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        std::fs::create_dir_all(root.join(SESSIONS))
            .map_err(|error| Error::Other(format!("jsonl directory: {error}")))?;
        Ok(Self { root })
    }

    /// The file of one session's stored record.
    fn session_path(&self, key: &str) -> PathBuf {
        let mut safe = String::with_capacity(key.len());
        for byte in key.bytes() {
            if byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' {
                safe.push(char::from(byte));
            } else {
                use std::fmt::Write as _;
                let _ = write!(safe, "%{byte:02X}");
            }
        }
        self.root.join(SESSIONS).join(format!("{safe}.jsonl"))
    }

    /// Reads every session record, newest first.
    fn read_sessions(&self) -> Result<Vec<StoredSession>> {
        let dir = self.root.join(SESSIONS);
        let entries = std::fs::read_dir(&dir)
            .map_err(|error| Error::Other(format!("jsonl sessions: {error}")))?;
        let mut sessions = Vec::new();
        for entry in entries.flatten() {
            let Ok(text) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            for line in text.lines().filter(|line| !line.trim().is_empty()) {
                sessions.push(decode::<StoredSession>(line, "session")?);
            }
        }
        sessions.sort_by_key(|session| std::cmp::Reverse(session.created_at));
        Ok(sessions)
    }

    /// Reads one ledger file, skipping lines this build cannot parse.
    fn read_ledger<T: serde::de::DeserializeOwned>(&self, name: &str) -> Vec<T> {
        let Ok(text) = std::fs::read_to_string(self.root.join(format!("{name}.jsonl"))) else {
            return Vec::new();
        };
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    /// Rewrites one ledger file with the given rows.
    fn write_ledger<T: serde::Serialize>(&self, name: &str, rows: &[T]) -> Result<()> {
        let text = rows
            .iter()
            .map(serde_json::to_string)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|error| Error::Other(format!("jsonl {name}: {error}")))?
            .join("\n");
        write_atomic(&self.root.join(format!("{name}.jsonl")), text.as_bytes())
    }
}

/// One decoded line, with the name of what failed.
fn decode<T: serde::de::DeserializeOwned>(line: &str, what: &str) -> Result<T> {
    serde_json::from_str(line)
        .map_err(|error| Error::Other(format!("jsonl {what} is corrupt: {error}")))
}

/// Writes `bytes` to `path` through a temporary file and a rename, so a
/// reader never sees a half-written file.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| Error::Other(format!("jsonl directory: {error}")))?;
    }
    let temporary = path.with_extension("jsonl.tmp");
    std::fs::write(&temporary, bytes)
        .map_err(|error| Error::Other(format!("jsonl write: {error}")))?;
    std::fs::rename(&temporary, path)
        .map_err(|error| Error::Other(format!("jsonl rename: {error}")))
}

#[async_trait]
impl SessionDirectory for JsonlDirectory {
    async fn sessions(&self) -> Result<Vec<StoredSession>> {
        self.read_sessions()
    }

    async fn save_session(&self, session: &StoredSession) -> Result<()> {
        let line = serde_json::to_string(session)
            .map_err(|error| Error::Other(format!("jsonl session: {error}")))?;
        write_atomic(&self.session_path(&session.key), line.as_bytes())
    }

    async fn delete_session(&self, key: &str) -> Result<()> {
        let path = self.session_path(key);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::Other(format!("jsonl delete: {error}"))),
        }
        let costs: Vec<CostRecord> = self
            .read_ledger::<CostRecord>(COSTS)
            .into_iter()
            .filter(|record| record.session != key)
            .collect();
        self.write_ledger(COSTS, &costs)?;
        let requests: Vec<RequestRecord> = self
            .read_ledger::<RequestRecord>(REQUESTS)
            .into_iter()
            .filter(|record| record.session != key)
            .collect();
        self.write_ledger(REQUESTS, &requests)?;
        Ok(())
    }

    async fn clear_data(&self) -> Result<()> {
        let sessions = self.root.join(SESSIONS);
        if let Ok(entries) = std::fs::read_dir(&sessions) {
            for entry in entries.flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        for name in [COSTS, REQUESTS, EFFECTS] {
            let _ = std::fs::remove_file(self.root.join(format!("{name}.jsonl")));
        }
        Ok(())
    }

    async fn repair_interrupted(&self) -> Result<usize> {
        let mut repaired = 0;
        for mut session in self.read_sessions()? {
            if session.phase == Phase::Running {
                session.phase = Phase::Idle;
                self.save_session(&session).await?;
                repaired += 1;
            }
        }
        Ok(repaired)
    }

    async fn record_cost(&self, record: &CostRecord) -> Result<()> {
        let mut rows: Vec<CostRecord> = self.read_ledger(COSTS);
        rows.retain(|row| !(row.session == record.session && row.index == record.index));
        rows.push(record.clone());
        self.write_ledger(COSTS, &rows)
    }

    async fn costs(&self, session: Option<&str>) -> Result<Vec<CostRecord>> {
        let mut rows: Vec<CostRecord> = self
            .read_ledger::<CostRecord>(COSTS)
            .into_iter()
            .filter(|record| session.is_none_or(|key| record.session == key))
            .collect();
        rows.sort_by(|left, right| {
            (left.recorded_at, left.session.as_str(), left.index).cmp(&(
                right.recorded_at,
                right.session.as_str(),
                right.index,
            ))
        });
        Ok(rows)
    }

    async fn record_request(&self, record: &RequestRecord) -> Result<()> {
        let mut rows: Vec<RequestRecord> = self.read_ledger(REQUESTS);
        rows.retain(|row| row.id != record.id);
        rows.push(record.clone());
        self.write_ledger(REQUESTS, &rows)
    }

    async fn requests(&self, session: Option<&str>) -> Result<Vec<RequestRecord>> {
        let mut rows: Vec<RequestRecord> = self
            .read_ledger::<RequestRecord>(REQUESTS)
            .into_iter()
            .filter(|record| session.is_none_or(|key| record.session == key))
            .collect();
        rows.sort_by(|left, right| {
            (left.started_at, left.id.as_str()).cmp(&(right.started_at, right.id.as_str()))
        });
        Ok(rows)
    }

    async fn requests_since(&self, since: Option<&str>) -> Result<Vec<RequestRecord>> {
        let mut rows: Vec<RequestRecord> = self
            .read_ledger::<RequestRecord>(REQUESTS)
            .into_iter()
            .filter(|record| {
                since.is_none_or(|since| record.started_at.to_rfc3339().as_str() >= since)
            })
            .collect();
        rows.sort_by(|left, right| {
            (left.started_at, left.id.as_str()).cmp(&(right.started_at, right.id.as_str()))
        });
        Ok(rows)
    }

    async fn requests_query(
        &self,
        query: &norte_code_wire::request_query::RequestQuery,
    ) -> Result<Vec<RequestRecord>> {
        let mut rows: Vec<RequestRecord> = self
            .read_ledger(REQUESTS)
            .into_iter()
            .filter(|record| query.filters.iter().all(|filter| keeps(record, filter)))
            .collect();
        rows.sort_by(|left, right| {
            let mut order = std::cmp::Ordering::Equal;
            for rule in &query.order {
                order = order.then_with(|| compare(left, right, rule));
            }
            order.then_with(|| {
                (left.started_at, left.id.as_str()).cmp(&(right.started_at, right.id.as_str()))
            })
        });
        let start = usize::try_from(query.offset.unwrap_or(0)).unwrap_or(usize::MAX);
        let rows = rows.into_iter().skip(start);
        Ok(match query.limit {
            Some(limit) => rows
                .take(usize::try_from(limit).unwrap_or(usize::MAX))
                .collect(),
            None => rows.collect(),
        })
    }

    async fn effect_started(
        &self,
        session: SessionId,
        call_id: CallId,
        tool: &str,
        epoch: &str,
    ) -> Result<()> {
        let mut rows: Vec<EffectRow> = self.read_ledger(EFFECTS);
        rows.retain(|row| !(row.session == session && row.call_id == call_id));
        rows.push(EffectRow {
            session,
            call_id,
            tool: tool.to_owned(),
            epoch: epoch.to_owned(),
            done: false,
            is_error: None,
        });
        self.write_ledger(EFFECTS, &rows)
    }

    async fn effect_finished(
        &self,
        session: SessionId,
        call_id: CallId,
        is_error: bool,
    ) -> Result<()> {
        let mut rows: Vec<EffectRow> = self.read_ledger(EFFECTS);
        for row in rows
            .iter_mut()
            .filter(|row| row.session == session && row.call_id == call_id)
        {
            row.done = true;
            row.is_error = Some(is_error);
        }
        self.write_ledger(EFFECTS, &rows)
    }

    async fn unfinished_effects(&self) -> Result<Vec<PendingEffect>> {
        let rows: Vec<EffectRow> = self.read_ledger(EFFECTS);
        Ok(rows
            .into_iter()
            .filter(|row| !row.done)
            .map(|row| PendingEffect {
                session: row.session,
                call_id: row.call_id,
                tool: row.tool,
            })
            .collect())
    }
}

/// One journaled effect, as the file holds it.
#[derive(serde::Deserialize, serde::Serialize)]
struct EffectRow {
    session: SessionId,
    call_id: CallId,
    tool: String,
    epoch: String,
    done: bool,
    is_error: Option<bool>,
}

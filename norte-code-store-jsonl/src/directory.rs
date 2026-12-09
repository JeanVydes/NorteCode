//! A [`SessionDirectory`] that keeps each session in JSON Lines files.
//!
//! One file per session holds its stored record, and three more hold the ledgers
//! that are not about one session: costs, requests and the effect journal.
//! A ledger row is appended, and a read replays the file in order, so the last
//! line for an id is the one that counts. Every write of a file is serialized
//! against the others in this process and lands through a rename, so a reader
//! never sees half a line and two writers never lose each other's rows.
//!
//! The filesystem work is blocking, so every port method hands it to the
//! blocking pool: the async executor only waits, and the directory's lock is
//! taken inside that task, never held across an `.await` of the caller's.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use norte::{CallId, Error, Result, SessionId};
use norte_code_core::costs::CostRecord;
use norte_code_core::directory::{PendingEffect, SessionDirectory, StoredSession};
use norte_code_core::request_record::RequestRecord;
use norte_code_wire::Phase;

use norte_code_core::request_query_memory::{compare, keeps};

/// A directory backed by JSON Lines files under one root.
#[derive(Debug)]
pub struct JsonlDirectory {
    root: PathBuf,
    /// Serializes every read-modify-write and every file write. Shared with
    /// the blocking task that does the work, hence the `Arc`.
    lock: Arc<Mutex<()>>,
}

/// The files the directory keeps, one per kind of row.
const SESSIONS: &str = "sessions";
const COSTS: &str = "costs";
const REQUESTS: &str = "requests";
const EFFECTS: &str = "effects";

/// What a blocking section works on: the root and the lock it must hold.
///
/// It is `'static` and `Send`, so the section can run on the blocking pool
/// while the executor thread is free.
#[derive(Clone)]
struct Files {
    root: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl Files {
    /// Runs `work` with the directory locked.
    ///
    /// A poisoned lock is still usable: the files are the state, and a panic in
    /// one writer left them consistent because every write is a rename.
    fn locked<T>(&self, work: impl FnOnce() -> T) -> T {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        work()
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

    /// The file of one ledger.
    fn ledger_path(&self, name: &str) -> PathBuf {
        self.root.join(format!("{name}.jsonl"))
    }

    /// Reads every session record, newest first.
    fn read_sessions(&self) -> Result<Vec<StoredSession>> {
        let dir = self.root.join(SESSIONS);
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(Error::Other(format!("jsonl sessions: {error}"))),
        };
        let mut sessions = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| Error::Other(format!("jsonl sessions: {error}")))?;
            let text = std::fs::read_to_string(entry.path())
                .map_err(|error| Error::Other(format!("jsonl sessions: {error}")))?;
            for line in text.lines().filter(|line| !line.trim().is_empty()) {
                sessions.push(decode::<StoredSession>(line, "session")?);
            }
        }
        sessions.sort_by_key(|session| std::cmp::Reverse(session.created_at));
        Ok(sessions)
    }

    /// Replays one ledger, keeping the last row for each key.
    ///
    /// A missing file is an empty ledger. Any other failure, and a line this
    /// build cannot parse, is an error: reading it as an empty ledger would
    /// let the next write drop every row that was not understood.
    fn read_ledger<T: serde::de::DeserializeOwned>(
        &self,
        name: &str,
        key: impl Fn(&T) -> String,
    ) -> Result<Vec<T>> {
        let path = self.ledger_path(name);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(Error::Other(format!("jsonl {name}: {error}"))),
        };
        let mut rows: Vec<T> = Vec::new();
        let mut positions: HashMap<String, usize> = HashMap::new();
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let row: T = decode(line, name)?;
            if let Some(&index) = positions.get(&key(&row)) {
                rows[index] = row;
            } else {
                positions.insert(key(&row), rows.len());
                rows.push(row);
            }
        }
        Ok(rows)
    }

    /// Appends rows to one ledger, one line each.
    fn append_ledger<T: serde::Serialize>(&self, name: &str, rows: &[T]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        append(&self.ledger_path(name), &lines(name, rows)?)
    }

    /// Rewrites one ledger with the given rows.
    ///
    /// Only a delete or a compaction needs it; ordinary writes append.
    fn write_ledger<T: serde::Serialize>(&self, name: &str, rows: &[T]) -> Result<()> {
        write_atomic(&self.ledger_path(name), &lines(name, rows)?)
    }
}

/// Rows as the text of a ledger: every row ends with a newline, the last one
/// included, because the next append writes straight after it.
fn lines<T: serde::Serialize>(name: &str, rows: &[T]) -> Result<Vec<u8>> {
    let mut text = String::new();
    for row in rows {
        text.push_str(
            &serde_json::to_string(row)
                .map_err(|error| Error::Other(format!("jsonl {name}: {error}")))?,
        );
        text.push('\n');
    }
    Ok(text.into_bytes())
}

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
        Ok(Self {
            root,
            lock: Arc::new(Mutex::new(())),
        })
    }

    /// The blocking section's view of this directory.
    fn files(&self) -> Files {
        Files {
            root: self.root.clone(),
            lock: Arc::clone(&self.lock),
        }
    }

    /// Runs `work` with the directory locked, on the blocking pool.
    ///
    /// The lock is taken inside the pool's task, so no executor thread waits
    /// on a file read, and no write runs without it.
    async fn blocking<T, F>(&self, work: F) -> Result<T>
    where
        F: FnOnce(&Files) -> T + Send + 'static,
        T: Send + 'static,
    {
        let files = self.files();
        norte_code_core::offload::offload(move || files.locked(|| work(&files)))
            .await
            .map_err(|error| Error::Other(format!("jsonl directory: {error}")))
    }
}

/// One decoded line, with the name of what failed.
fn decode<T: serde::de::DeserializeOwned>(line: &str, what: &str) -> Result<T> {
    serde_json::from_str(line)
        .map_err(|error| Error::Other(format!("jsonl {what} is corrupt: {error}")))
}

/// Appends `bytes` to `path`, creating it when it does not exist.
fn append(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write as _;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| Error::Other(format!("jsonl directory: {error}")))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| Error::Other(format!("jsonl append: {error}")))?;
    file.write_all(bytes)
        .map_err(|error| Error::Other(format!("jsonl append: {error}")))
}

/// Writes `bytes` to `path` through a temporary file and a rename, so a
/// reader never sees a half-written file.
///
/// The temporary name carries the process and a counter: two writers of the
/// same file must not share it, or one renames the other's half-written text.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| Error::Other(format!("jsonl directory: {error}")))?;
    }
    let temporary = path.with_extension(format!(
        "jsonl.{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&temporary, bytes)
        .map_err(|error| Error::Other(format!("jsonl write: {error}")))?;
    std::fs::rename(&temporary, path).map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        Error::Other(format!("jsonl rename: {error}"))
    })
}

#[async_trait]
impl SessionDirectory for JsonlDirectory {
    async fn sessions(&self) -> Result<Vec<StoredSession>> {
        self.blocking(Files::read_sessions).await?
    }

    async fn save_session(&self, session: &StoredSession) -> Result<()> {
        let line = serde_json::to_string(session)
            .map_err(|error| Error::Other(format!("jsonl session: {error}")))?;
        let key = session.key.clone();
        self.blocking(move |files| write_atomic(&files.session_path(&key), line.as_bytes()))
            .await?
    }

    async fn delete_session(&self, key: &str) -> Result<()> {
        let key = key.to_owned();
        self.blocking(move |files| {
            match std::fs::remove_file(files.session_path(&key)) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(Error::Other(format!("jsonl delete: {error}"))),
            }
            let costs: Vec<CostRecord> = files
                .read_ledger::<CostRecord>(COSTS, |row| format!("{}#{}", row.session, row.index))?
                .into_iter()
                .filter(|record| record.session != key)
                .collect();
            files.write_ledger(COSTS, &costs)?;
            let requests: Vec<RequestRecord> = files
                .read_ledger::<RequestRecord>(REQUESTS, |row| row.id.clone())?
                .into_iter()
                .filter(|record| record.session != key)
                .collect();
            files.write_ledger(REQUESTS, &requests)
        })
        .await?
    }

    async fn clear_data(&self) -> Result<()> {
        self.blocking(|files| {
            let sessions = files.root.join(SESSIONS);
            match std::fs::read_dir(&sessions) {
                Ok(entries) => {
                    for entry in entries {
                        let entry = entry
                            .map_err(|error| Error::Other(format!("jsonl sessions: {error}")))?;
                        std::fs::remove_file(entry.path())
                            .map_err(|error| Error::Other(format!("jsonl delete: {error}")))?;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(Error::Other(format!("jsonl sessions: {error}"))),
            }
            for name in [COSTS, REQUESTS, EFFECTS] {
                match std::fs::remove_file(files.ledger_path(name)) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(Error::Other(format!("jsonl clear: {error}"))),
                }
            }
            Ok(())
        })
        .await?
    }

    async fn repair_interrupted(&self) -> Result<usize> {
        let interrupted: Vec<StoredSession> = self
            .blocking(Files::read_sessions)
            .await??
            .into_iter()
            .filter(|session| session.phase == Phase::Running)
            .collect();
        for mut session in interrupted.iter().cloned() {
            session.phase = Phase::Idle;
            self.save_session(&session).await?;
        }
        Ok(interrupted.len())
    }

    async fn record_cost(&self, record: &CostRecord) -> Result<()> {
        let record = record.clone();
        self.blocking(move |files| files.append_ledger(COSTS, std::slice::from_ref(&record)))
            .await?
    }

    async fn costs(&self, session: Option<&str>) -> Result<Vec<CostRecord>> {
        let mut rows = self
            .blocking(|files| {
                files.read_ledger::<CostRecord>(COSTS, |row| {
                    format!("{}#{}", row.session, row.index)
                })
            })
            .await??;
        rows.retain(|record| session.is_none_or(|key| record.session == key));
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
        let record = record.clone();
        self.blocking(move |files| files.append_ledger(REQUESTS, std::slice::from_ref(&record)))
            .await?
    }

    async fn requests(&self, session: Option<&str>) -> Result<Vec<RequestRecord>> {
        let mut rows = self
            .blocking(|files| files.read_ledger::<RequestRecord>(REQUESTS, |row| row.id.clone()))
            .await??;
        rows.retain(|record| session.is_none_or(|key| record.session == key));
        rows.sort_by(|left, right| {
            (left.started_at, left.id.as_str()).cmp(&(right.started_at, right.id.as_str()))
        });
        Ok(rows)
    }

    async fn requests_since(&self, since: Option<&str>) -> Result<Vec<RequestRecord>> {
        let mut rows = self
            .blocking(|files| files.read_ledger::<RequestRecord>(REQUESTS, |row| row.id.clone()))
            .await??;
        rows.retain(|record| {
            since.is_none_or(|since| record.started_at.to_rfc3339().as_str() >= since)
        });
        rows.sort_by(|left, right| {
            (left.started_at, left.id.as_str()).cmp(&(right.started_at, right.id.as_str()))
        });
        Ok(rows)
    }

    async fn requests_query(
        &self,
        query: &norte_code_wire::request_query::RequestQuery,
    ) -> Result<Vec<RequestRecord>> {
        let mut rows = self
            .blocking(|files| files.read_ledger::<RequestRecord>(REQUESTS, |row| row.id.clone()))
            .await??;
        rows.retain(|record| query.filters.iter().all(|filter| keeps(record, filter)));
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
        let row = EffectRow {
            session,
            call_id,
            tool: tool.to_owned(),
            epoch: epoch.to_owned(),
            done: false,
            is_error: None,
        };
        self.blocking(move |files| files.append_ledger(EFFECTS, std::slice::from_ref(&row)))
            .await?
    }

    async fn effect_finished(
        &self,
        session: SessionId,
        call_id: CallId,
        is_error: bool,
    ) -> Result<()> {
        self.blocking(move |files| {
            let mut rows: Vec<EffectRow> = files.read_ledger::<EffectRow>(EFFECTS, |row| {
                format!("{}#{}", row.session, row.call_id)
            })?;
            for row in rows
                .iter_mut()
                .filter(|row| row.session == session && row.call_id == call_id)
            {
                row.done = true;
                row.is_error = Some(is_error);
            }
            files.write_ledger(EFFECTS, &rows)
        })
        .await?
    }

    async fn unfinished_effects(&self) -> Result<Vec<PendingEffect>> {
        let rows: Vec<EffectRow> = self
            .blocking(|files| {
                files.read_ledger::<EffectRow>(EFFECTS, |row| {
                    format!("{}#{}", row.session, row.call_id)
                })
            })
            .await??;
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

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

mod cleanup;
mod effects;
mod ledger;

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use norte::{Error, Result};
use norte_code_core::directory::{SessionDirectory, StoredSession};
use norte_code_wire::Phase;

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

    fn save_session(&self, row: &StoredSession) -> Result<()> {
        let line = serde_json::to_vec(row)
            .map_err(|error| Error::Other(format!("jsonl session: {error}")))?;
        write_atomic(&self.session_path(&row.key), &line)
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
            if entry.path().extension().is_none_or(|ext| ext != "jsonl") {
                continue;
            }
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
                let stored = rows
                    .get_mut(index)
                    .ok_or_else(|| Error::Other(format!("jsonl {name}: invalid row position")))?;
                *stored = row;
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
        F: FnOnce(&Files) -> Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let files = self.files();
        norte_code_core::offload::offload(move || {
            files.locked(|| {
                files.recover()?;
                work(&files)
            })
        })
        .await
        .map_err(|error| Error::Other(format!("jsonl directory: {error}")))?
    }
}

/// One decoded line, with the name of what failed.
fn decode<T: serde::de::DeserializeOwned>(line: &str, what: &str) -> Result<T> {
    serde_json::from_str(line)
        .map_err(|error| Error::Other(format!("jsonl {what} is corrupt: {error}")))
}

/// Appends `bytes` to `path`, creating it when it does not exist.
fn append(path: &Path, bytes: &[u8]) -> Result<()> {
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
        .and_then(|()| file.sync_data())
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
    let file = std::fs::File::create(&temporary).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    if let Err(error) = file {
        let _ = std::fs::remove_file(&temporary);
        return Err(Error::Other(format!("jsonl write: {error}")));
    }
    std::fs::rename(&temporary, path).map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        Error::Other(format!("jsonl rename: {error}"))
    })
}

#[async_trait]
impl SessionDirectory for JsonlDirectory {
    async fn sessions(&self) -> Result<Vec<StoredSession>> {
        self.blocking(Files::read_sessions).await
    }

    async fn save_session(&self, session: &StoredSession) -> Result<()> {
        let row = session.clone();
        self.blocking(move |files| files.save_session(&row)).await
    }

    async fn delete_session(&self, key: &str) -> Result<()> {
        let intent = cleanup::Cleanup::Delete(key.to_owned());
        self.blocking(move |files| files.cleanup(&intent)).await
    }

    async fn clear_data(&self) -> Result<()> {
        self.blocking(|files| files.cleanup(&cleanup::Cleanup::Clear))
            .await
    }

    async fn repair_interrupted(&self) -> Result<usize> {
        self.blocking(|files| {
            let mut count = 0_usize;
            for mut session in files
                .read_sessions()?
                .into_iter()
                .filter(|row| row.phase == Phase::Running)
            {
                session.phase = Phase::Idle;
                files.save_session(&session)?;
                count = count.saturating_add(1);
            }
            Ok(count)
        })
        .await
    }
}

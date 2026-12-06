//! A `SQLite` [`norte_code_protocol::Store`] and [`norte::BlobStore`] for Norte Code.
//!
//! Implements Norte's durability contract with compare-and-swap on the session
//! version and one transaction per commit, and adds Norte Code's own tables
//! (logical sessions, settings and blobs). It passes Norte's
//! `store_conformance` test suite.
//!
//! `SQLite` is synchronous, so every call runs on the blocking pool behind one
//! connection guarded by a mutex. That is enough for a single desktop host; a
//! server build would pool connections instead.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::ops::AsyncFnOnce;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use crate::costs::CostRecord;
use crate::request_query::RequestQuerySql;
use crate::store::{Commit, Node, Session, Store, StoreError, StoreResult};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use norte::{BlobId, BlobStore, CallId, Error, NodeId, Result, SessionId};
use norte_code_wire::{Phase, SessionTitleSource};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// A failure opening or configuring the database file.
#[derive(Debug, Error)]
pub enum SqliteError {
    /// The database could not be opened or migrated.
    #[error("sqlite: {0}")]
    Sqlite(#[from] sea_orm::DbErr),
    /// The database directory could not be created.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// One logical session as Norte Code's own tables hold it.
///
/// The Norte session id is where the conversation lives; the rest is host
/// bookkeeping a client needs to list and resume work.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSession {
    /// The stable client-facing key.
    pub key: String,
    /// The Norte session it maps to.
    pub norte: SessionId,
    /// The user-visible title, when one was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Who named the session.
    #[serde(default)]
    pub title_source: SessionTitleSource,
    /// The provider that served the session.
    ///
    /// It has a column of its own: a provider and a model are two facts, and a
    /// row that carried both in one string had to be split again to be read.
    #[serde(default)]
    pub provider: String,
    /// The model id the session last used.
    pub model: String,
    /// When the session was created.
    pub created_at: DateTime<Utc>,
    /// The last phase Norte Code observed, as its protocol names it.
    pub phase: Phase,
    /// Host counters (billed messages, reported cost), opaque to the store.
    #[serde(default)]
    pub stats: Value,
    /// Tools this session refuses without asking again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub denied_tools: Vec<String>,
    /// Tools this session allows without asking again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_tools: Vec<String>,
    /// The Norte session this one was compacted from, when it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compacted_from: Option<SessionId>,
    /// The directory the session was working in, when the host recorded one.
    ///
    /// A session is about a tree: a path it read, a file it wrote, the project
    /// instructions it was given. Resuming one from another directory was
    /// resuming it somewhere the work does not apply — the tools re-root at the
    /// process's own directory, so a resumed session silently read the wrong
    /// files. The host stores where it was and goes back there.
    ///
    /// It is optional and it is in the blob rather than in a column: a session
    /// stored before this field existed has no directory, and a schema a reader
    /// has to migrate is a schema every reader has to keep a copy of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
}

/// How one request ended.
///
/// It is an enum and not a word because a reader that matched on the word had a
/// catch-all arm, so a status this build did not know was counted as an error —
/// silently, and wrongly. A row written by a newer build is a parse error that
/// names the variant, which is a thing to act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestStatus {
    /// The provider answered.
    Ok,
    /// The request failed.
    Error,
    /// The caller stopped it.
    Cancelled,
    /// No provider call backs this row: it was rebuilt from the usage a
    /// committed message already carried, so tokens are known and latency is
    /// not. Counting it as `Ok` put zero-duration samples in every latency
    /// report.
    Reconstructed,
}

impl RequestStatus {
    /// Reads the word the column holds.
    ///
    /// An unknown word is an error and not a default: a row written by a newer
    /// build is a thing to report, and counting it as an error — which is what
    /// a catch-all arm did — is a wrong number nobody can trace.
    ///
    /// # Errors
    ///
    /// Returns a message naming the row and the word when the word is not one
    /// this build knows.
    fn parse(word: &str, what: &str) -> std::result::Result<Self, Fault> {
        match word {
            "ok" => Ok(Self::Ok),
            "error" => Ok(Self::Error),
            "cancelled" => Ok(Self::Cancelled),
            "reconstructed" => Ok(Self::Reconstructed),
            other => Err(Fault::Corrupt {
                what: format!("the status of {what}"),
                reason: format!("`{other}` is not a status this build knows"),
            }),
        }
    }

    /// The word the column holds.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
            Self::Reconstructed => "reconstructed",
        }
    }
}

impl std::fmt::Display for RequestStatus {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// One provider request, with everything a local telemetry report needs.
///
/// A request row is written even when the provider fails, so the report counts
/// attempts rather than only billed answers. Token and cost fields stay
/// optional: `None` means the provider did not report that counter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RequestRecord {
    /// A stable request id.
    pub id: String,
    /// The logical session key.
    pub session: String,
    /// The Norte session the request belongs to.
    pub norte_session: String,
    /// The turn inside that session.
    pub turn: u64,
    /// The provider id.
    pub provider: String,
    /// The model id.
    pub model: String,
    /// The base `URL` the request went to, when the provider declares one.
    ///
    /// A column rather than a metadata key because it is grouped and filtered
    /// on: one provider id can serve from more than one endpoint, and a latency
    /// change is worth attributing to one of them.
    pub endpoint: Option<String>,
    /// When the request started.
    pub started_at: DateTime<Utc>,
    /// How long the request took, including streaming.
    pub duration_ms: u64,
    /// Time to the first output event, including text, reasoning, tool, or media output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<u64>,
    /// Time to the first visible text or refusal delta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_text_ms: Option<u64>,
    /// Time to the last answer delta, when one arrived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_token_ms: Option<u64>,
    /// HTTP status returned for the request, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    /// Connection retries performed before the response, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_count: Option<u32>,
    /// Number of output chunks observed in the stream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_chunk_count: Option<u64>,
    /// Longest observed gap between output chunks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_inter_chunk_gap_ms: Option<u64>,
    /// Model name reported by the response when it differs from the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
    /// Prompt tokens the provider reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    /// Answer tokens the provider reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    /// Reasoning tokens the provider reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    /// Prompt tokens served from the provider cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    /// Prompt tokens written to the provider cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    /// A local bytes/4 estimate, used only when usage is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_input_tokens: Option<u64>,
    /// Whether the provider served any prompt token from cache.
    pub cache_hit: bool,
    /// Tools the model called in this request, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<String>,
    /// The reasoning setting the request carried.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    /// Whether the command sandbox was enabled for this request's run.
    #[serde(default)]
    pub sandbox: bool,
    /// Whether that sandbox allowed network access.
    #[serde(default)]
    pub sandbox_network: bool,
    /// The generation parameters the request carried.
    #[serde(default)]
    pub params: Value,
    /// The vendor extensions the request carried.
    #[serde(default)]
    pub extensions: Value,
    /// Anything else the host measured.
    #[serde(default)]
    pub metadata: Value,
    /// The cost the provider reported, in USD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// Why generation stopped, as the wire named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
    /// How the request ended.
    pub status: RequestStatus,
    /// The provider or transport error, when the request failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The kind of provider failure, when the request failed.
    ///
    /// The typed half of `error`: a report should count rate limits without
    /// parsing messages.
    pub error_kind: Option<String>,
    /// How long the provider asked the caller to wait before retrying.
    pub retry_after_ms: Option<u64>,
}

/// A tool call that started but never recorded finishing.
///
/// At startup these are the calls a crash may have interrupted. A journaled
/// tool is not run again with the same call id, because its effect may already
/// have happened while Norte only guarantees commit-at-most-once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingEffect {
    /// The session the call belongs to.
    pub session: SessionId,
    /// The call that started.
    pub call_id: CallId,
    /// The tool that started.
    pub tool: String,
}

/// Norte Code's own persistence, beside Norte's [`Store`].
///
/// The agent keeps an in-memory map for speed and mirrors every change here so a
/// restart can rebuild it.
#[async_trait]
pub trait SessionDirectory: Send + Sync {
    /// Every stored session, newest first.
    ///
    /// # Errors
    ///
    /// Propagates a database failure.
    async fn sessions(&self) -> Result<Vec<StoredSession>>;
    /// Inserts or replaces one session.
    ///
    /// # Errors
    ///
    /// Propagates a database failure.
    async fn save_session(&self, session: &StoredSession) -> Result<()>;
    /// Removes one session and everything the database holds for it.
    ///
    /// The key, the Norte session it names, its node tree, and the cost,
    /// telemetry, and effect rows written under either the
    /// key or the session id. Missing keys are not an error. It is one
    /// transaction, because a delete that removes the key and leaves the rows
    /// behind is a database that grows a little with every session forgotten.
    ///
    /// # Errors
    ///
    /// Propagates a database failure.
    async fn delete_session(&self, key: &str) -> Result<()>;
    /// Reads a blob's byte count without loading the payload, when supported.
    async fn blob_size(&self, _id: BlobId) -> Result<Option<u64>> {
        Ok(None)
    }
    /// Removes all session data, telemetry, artifacts and pending interactions.
    /// Configuration stored in the settings table is preserved.
    async fn clear_data(&self) -> Result<()>;
    /// Marks stored phases that cannot survive a process as idle.
    ///
    /// `streaming` describes a live turn; a hard kill leaves it behind, and no
    /// process is streaming that session after a restart. Returns how many rows
    /// changed.
    ///
    /// # Errors
    ///
    /// Propagates a database failure.
    async fn repair_interrupted(&self) -> Result<usize>;
    /// Records one model request in the cost ledger.
    ///
    /// The key is `(session, index)`, so recording the same request twice
    /// replaces its row rather than duplicating the spend.
    ///
    /// # Errors
    ///
    /// Propagates a database failure.
    async fn record_cost(&self, record: &CostRecord) -> Result<()>;
    /// Every ledger row, optionally only one session's, oldest first.
    ///
    /// # Errors
    ///
    /// Propagates a database failure.
    async fn costs(&self, session: Option<&str>) -> Result<Vec<CostRecord>>;
    /// Records one provider request for local telemetry.
    ///
    /// The id is the key, so replaying the same request replaces its row.
    ///
    /// # Errors
    ///
    /// Propagates a database failure.
    async fn record_request(&self, record: &RequestRecord) -> Result<()>;
    /// Every telemetry request, optionally only one session's, oldest first.
    ///
    /// # Errors
    ///
    /// Propagates a database failure.
    async fn requests(&self, session: Option<&str>) -> Result<Vec<RequestRecord>>;

    /// Every telemetry request started at or after `since`, oldest first.
    ///
    /// The time filter runs in the store, so a window never loads the whole
    /// history just to discard most of it.
    ///
    /// # Errors
    ///
    /// Propagates a database failure.
    async fn requests_since(&self, since: Option<&str>) -> Result<Vec<RequestRecord>>;

    /// The telemetry requests a query selects, in its own order and page.
    ///
    /// Every column can be filtered, ordered and paged, so the ledger never
    /// has to be loaded whole to read one provider's slow requests.
    ///
    /// # Errors
    ///
    /// Propagates a database failure, or names a column the query invented.
    async fn requests_query(
        &self,
        query: &norte_code_wire::request_query::RequestQuery,
    ) -> Result<Vec<RequestRecord>>;
    /// Records that a journaled tool is about to run.
    ///
    /// The engine calls it from the tool-metadata callback, immediately before
    /// the executor.
    ///
    /// # Errors
    ///
    /// Propagates a database failure.
    async fn effect_started(
        &self,
        session: SessionId,
        call_id: CallId,
        tool: &str,
        epoch: &str,
    ) -> Result<()>;
    /// Records that a journaled tool returned. A row that was never started is
    /// left alone (a denied call never reaches the metadata callback).
    ///
    /// # Errors
    ///
    /// Propagates a database failure.
    async fn effect_finished(
        &self,
        session: SessionId,
        call_id: CallId,
        is_error: bool,
    ) -> Result<()>;
    /// Every call that started and has no recorded finish, from any process.
    ///
    /// # Errors
    ///
    /// Propagates a database failure.
    async fn unfinished_effects(&self) -> Result<Vec<PendingEffect>>;
}

/// A directory that keeps everything in memory, for tests and one-shot runs.
#[derive(Debug, Default)]
pub struct InMemoryDirectory {
    sessions: Mutex<BTreeMap<String, StoredSession>>,
    effects: Mutex<BTreeMap<(SessionId, CallId), EffectEntry>>,
    costs: Mutex<BTreeMap<(String, u64), CostRecord>>,
    requests: Mutex<BTreeMap<String, RequestRecord>>,
}

#[derive(Debug)]
struct EffectEntry {
    tool: String,
    done: bool,
    #[allow(dead_code)]
    is_error: Option<bool>,
}

impl InMemoryDirectory {
    /// An empty directory.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl SessionDirectory for InMemoryDirectory {
    async fn sessions(&self) -> Result<Vec<StoredSession>> {
        let mut sessions: Vec<StoredSession> = self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        sessions.sort_by_key(|session| std::cmp::Reverse(session.created_at));
        Ok(sessions)
    }

    async fn save_session(&self, session: &StoredSession) -> Result<()> {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(session.key.clone(), session.clone());
        Ok(())
    }

    async fn delete_session(&self, key: &str) -> Result<()> {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(key);
        Ok(())
    }

    async fn clear_data(&self) -> Result<()> {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.effects
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.costs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        Ok(())
    }

    async fn repair_interrupted(&self) -> Result<usize> {
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let mut repaired = 0;
        for session in sessions.values_mut() {
            if session.phase == Phase::Streaming {
                session.phase = Phase::Idle;
                repaired += 1;
            }
        }
        Ok(repaired)
    }

    async fn record_cost(&self, record: &CostRecord) -> Result<()> {
        self.costs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((record.session.clone(), record.index), record.clone());
        Ok(())
    }

    async fn costs(&self, session: Option<&str>) -> Result<Vec<CostRecord>> {
        let costs = self.costs.lock().unwrap_or_else(PoisonError::into_inner);
        let mut records: Vec<CostRecord> = costs
            .values()
            .filter(|record| session.is_none_or(|key| record.session == key))
            .cloned()
            .collect();
        records.sort_by(|left, right| {
            (left.recorded_at, left.session.as_str(), left.index).cmp(&(
                right.recorded_at,
                right.session.as_str(),
                right.index,
            ))
        });
        Ok(records)
    }

    async fn record_request(&self, record: &RequestRecord) -> Result<()> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(record.id.clone(), record.clone());
        Ok(())
    }

    async fn requests(&self, session: Option<&str>) -> Result<Vec<RequestRecord>> {
        let requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        let mut records: Vec<RequestRecord> = requests
            .values()
            .filter(|record| session.is_none_or(|key| record.session == key))
            .cloned()
            .collect();
        records.sort_by(|left, right| {
            (left.started_at, left.id.as_str()).cmp(&(right.started_at, right.id.as_str()))
        });
        Ok(records)
    }

    async fn requests_query(
        &self,
        query: &norte_code_wire::request_query::RequestQuery,
    ) -> Result<Vec<RequestRecord>> {
        query
            .validate()
            .map_err(|error| Error::Other(error.to_string()))?;
        let requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        let mut records: Vec<RequestRecord> = requests
            .values()
            .filter(|record| query.filters.iter().all(|filter| keeps(record, filter)))
            .cloned()
            .collect();
        records.sort_by(|left, right| {
            let mut order = std::cmp::Ordering::Equal;
            for rule in &query.order {
                order = order.then_with(|| compare(left, right, rule));
            }
            order.then_with(|| {
                (left.started_at, left.id.as_str()).cmp(&(right.started_at, right.id.as_str()))
            })
        });
        let start = usize::try_from(query.offset.unwrap_or(0)).unwrap_or(usize::MAX);
        let records = records.into_iter().skip(start);
        Ok(match query.limit {
            Some(limit) => records
                .take(usize::try_from(limit).unwrap_or(usize::MAX))
                .collect(),
            None => records.collect(),
        })
    }

    async fn requests_since(&self, since: Option<&str>) -> Result<Vec<RequestRecord>> {
        let requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        let mut records: Vec<RequestRecord> = requests
            .values()
            .filter(|record| {
                since.is_none_or(|since| record.started_at.to_rfc3339().as_str() >= since)
            })
            .cloned()
            .collect();
        records.sort_by(|left, right| {
            (left.started_at, left.id.as_str()).cmp(&(right.started_at, right.id.as_str()))
        });
        Ok(records)
    }

    async fn effect_started(
        &self,
        session: SessionId,
        call_id: CallId,
        tool: &str,
        _epoch: &str,
    ) -> Result<()> {
        self.effects
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                (session, call_id),
                EffectEntry {
                    tool: tool.to_owned(),
                    done: false,
                    is_error: None,
                },
            );
        Ok(())
    }

    async fn effect_finished(
        &self,
        session: SessionId,
        call_id: CallId,
        is_error: bool,
    ) -> Result<()> {
        if let Some(entry) = self
            .effects
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(&(session, call_id))
        {
            entry.done = true;
            entry.is_error = Some(is_error);
        }
        Ok(())
    }

    async fn unfinished_effects(&self) -> Result<Vec<PendingEffect>> {
        Ok(self
            .effects
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(_, entry)| !entry.done)
            .map(|((session, call_id), entry)| PendingEffect {
                session: *session,
                call_id: *call_id,
                tool: entry.tool.clone(),
            })
            .collect())
    }
}

#[path = "sqlite_assets.rs"]
mod assets;
mod blobs;
mod graph;
mod telemetry;

/// A `SQLite` store: Norte's graph and blobs, plus host tables.
///
/// The connection is a `SeaORM` database, which is `sqlx` underneath. The
/// store's own SQL runs through it, and so do the queries the entity modules
/// build, so both see one connection pool, one transaction and one set of
/// pragmas.
pub struct SqliteStore {
    db: sea_orm::DatabaseConnection,
}

impl std::fmt::Debug for SqliteStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteStore").finish_non_exhaustive()
    }
}

impl SqliteStore {
    /// Opens (or creates) the database at `path`.
    ///
    /// # Errors
    ///
    /// Returns [`SqliteError`] when the file cannot be opened or migrated.
    pub async fn open(path: impl AsRef<Path>) -> std::result::Result<Self, SqliteError> {
        if let Some(parent) = path.as_ref().parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let store =
            Self::connect(&format!("sqlite://{}?mode=rwc", path.as_ref().display())).await?;
        assets::migrate(&store.db, &path.as_ref().with_extension("uploads.db")).await?;
        Ok(store)
    }

    /// An in-memory database, for tests and one-shot runs.
    ///
    /// # Errors
    ///
    /// Returns [`SqliteError`] when the schema cannot be created.
    pub async fn in_memory() -> std::result::Result<Self, SqliteError> {
        Self::connect("sqlite::memory:").await
    }

    async fn connect(url: &str) -> std::result::Result<Self, SqliteError> {
        use sea_orm::{ConnectOptions, ConnectionTrait};

        let mut options = ConnectOptions::new(url.to_owned());
        // One connection: SQLite allows one writer, and a pool of writers only
        // turns lock contention into `database is locked` errors.
        options.max_connections(1);
        options.sqlx_logging(false);
        let db = sea_orm::Database::connect(options).await?;
        let store = Self { db };
        let connection = &store.db;
        // A second writer waits instead of failing straight away.
        connection
            .execute_unprepared("PRAGMA busy_timeout = 5000")
            .await?;
        // WAL keeps readers from blocking the single writer; it is a no-op for
        // an in-memory database.
        let _ = connection
            .execute_unprepared("PRAGMA journal_mode = WAL")
            .await;
        connection
            .execute_unprepared("PRAGMA foreign_keys = ON")
            .await?;
        connection
            .execute_unprepared("PRAGMA synchronous = NORMAL")
            .await?;
        create_tables(connection).await?;
        connection.execute_unprepared(assets::SCHEMA).await?;
        connection.execute_unprepared(assets::MEDIA_VIEW).await?;
        Ok(store)
    }

    /// A transaction whose body awaits.
    ///
    /// The body gets the transaction by reference: it does not own it, so it
    /// cannot commit or roll it back itself.
    async fn transact_async<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: for<'a> AsyncFnOnce(&'a sea_orm::DatabaseTransaction) -> std::result::Result<T, Fault>
            + Send,
    {
        use sea_orm::TransactionError;

        match self.db.transaction_async(work).await {
            Ok(value) => Ok(value),
            Err(TransactionError::Connection(error)) => Err(Error::from(Fault::from(error))),
            Err(TransactionError::Transaction(fault)) => Err(Error::from(fault)),
        }
    }

    /// The database connection, for code that shares this store's file.
    ///
    /// The upload index writes the same database, so it goes through this
    /// connection instead of opening a second one.
    #[must_use]
    pub fn connection(&self) -> sea_orm::DatabaseConnection {
        self.db.clone()
    }

    /// The database handle, for a test that writes a row no public method
    /// writes.
    #[cfg(test)]
    fn db(&self) -> &sea_orm::DatabaseConnection {
        &self.db
    }

    /// Runs one statement outside the store, for a test that needs a row no
    /// public method writes.
    #[cfg(test)]
    async fn execute(
        &self,
        sql: &str,
        values: Vec<sea_orm::Value>,
    ) -> std::result::Result<u64, sea_orm::DbErr> {
        use sea_orm::ConnectionTrait;

        let statement =
            sea_orm::Statement::from_sql_and_values(sea_orm::DatabaseBackend::Sqlite, sql, values);
        self.db
            .execute_raw(statement)
            .await
            .map(|result| result.rows_affected())
    }

    /// Runs one query outside the store and returns every row as text.
    ///
    /// Every column is read as text, which is enough to compare a database
    /// before and after a migration: a changed value changes its text.
    #[cfg(test)]
    async fn query_text(&self, sql: &str) -> Vec<Vec<String>> {
        use sea_orm::ConnectionTrait;

        let statement =
            sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Sqlite, sql.to_owned());
        self.db
            .query_all_raw(statement)
            .await
            .expect("query")
            .into_iter()
            .map(|row| {
                (0..32)
                    .map_while(|index| match row.try_get_by_index::<String>(index) {
                        Ok(value) => Some(value),
                        Err(_) => match row.try_get_by_index::<i64>(index) {
                            Ok(number) => Some(number.to_string()),
                            Err(_) => match row.try_get_by_index::<f64>(index) {
                                Ok(number) => Some(number.to_string()),
                                Err(_) => Some("<null or blob>".to_owned()),
                            },
                        },
                    })
                    .collect()
            })
            .collect()
    }
}

/// Creates the tables this crate owns, from their entities.
///
/// The entity is the one declaration of a table's columns, so the schema is
/// generated from it instead of being written a second time as SQL. A table
/// that already exists is left as it is, which is what
/// `CREATE TABLE IF NOT EXISTS` does: an older database keeps the schema it was
/// written with, and the entity queries only read columns it already has.
async fn create_tables(
    connection: &sea_orm::DatabaseConnection,
) -> std::result::Result<(), sea_orm::DbErr> {
    use sea_orm::sea_query::Index;
    use sea_orm::{ConnectionTrait, Schema};

    use crate::entity::{
        blobs, costs, effects, logical_sessions, nodes, requests, session_compactions,
        session_node_owners, sessions, settings,
    };

    let schema = Schema::new(connection.get_database_backend());
    for mut table in [
        schema.create_table_from_entity(sessions::Entity),
        schema.create_table_from_entity(nodes::Entity),
        schema.create_table_from_entity(blobs::Entity),
        schema.create_table_from_entity(logical_sessions::Entity),
        schema.create_table_from_entity(settings::Entity),
        schema.create_table_from_entity(effects::Entity),
        schema.create_table_from_entity(costs::Entity),
        schema.create_table_from_entity(requests::Entity),
        schema.create_table_from_entity(session_node_owners::Entity),
        schema.create_table_from_entity(session_compactions::Entity),
    ] {
        let table = table.if_not_exists().to_owned();
        connection.execute(&table).await?;
    }
    // The indexes the store had, kept by name so an existing database keeps
    // them: the entity declares the table, and these are the columns a query
    // filters on.
    for index in [
        Index::create()
            .name("nodes_parent")
            .table(nodes::Entity)
            .col(nodes::Column::Parent),
        Index::create()
            .name("costs_recorded_at")
            .table(costs::Entity)
            .col(costs::Column::RecordedAt),
        Index::create()
            .name("costs_session")
            .table(costs::Entity)
            .col(costs::Column::Session),
        Index::create()
            .name("requests_started_at")
            .table(requests::Entity)
            .col(requests::Column::StartedAt),
        Index::create()
            .name("requests_session")
            .table(requests::Entity)
            .col(requests::Column::Session),
        Index::create()
            .name("requests_provider")
            .table(requests::Entity)
            .col(requests::Column::Provider),
        Index::create()
            .name("requests_model")
            .table(requests::Entity)
            .col(requests::Column::Model),
    ] {
        let index = index.if_not_exists().to_owned();
        connection.execute(&index).await?;
    }
    Ok(())
}

/// The internal error a blocking section can raise.
///
/// It exists because a `SQLite` call fails with a driver error while the
/// store also has to raise Norte's typed errors; the conversion happens at the
/// boundary, once.
#[derive(Debug, Error)]
enum Fault {
    #[error("sqlite: {0}")]
    Db(#[from] sea_orm::DbErr),
    #[error("sqlite: {0}")]
    Sqlx(#[from] sea_orm::sqlx::Error),
    #[error("store conflict on session {session}: expected {expected:?}, found {actual}")]
    Conflict {
        session: SessionId,
        expected: Option<u64>,
        actual: u64,
    },
    #[error("session not found: {0}")]
    SessionNotFound(SessionId),
    #[error("{0}")]
    InvalidInput(String),
    #[error("{what} is corrupt: {reason}")]
    Corrupt { what: String, reason: String },
}

const MAX_NODE_JSON_BYTES: i64 = 1_048_576;

fn sqlite_u64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn rust_u64(value: i64, what: &str) -> Result<u64> {
    u64::try_from(value).map_err(|error| {
        Error::from(Fault::Corrupt {
            what: what.to_owned(),
            reason: error.to_string(),
        })
    })
}

impl From<Fault> for Error {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Db(error) => Error::Other(format!("sqlite: {error}")),
            Fault::Sqlx(error) => Error::Other(format!("sqlite: {error}")),
            Fault::Conflict {
                session,
                expected,
                actual,
            } => Error::Other(format!(
                "store conflict on session {session}: expected version {expected:?}, found {actual}"
            )),
            Fault::SessionNotFound(session) => {
                Error::Other(format!("session not found: {session}"))
            }
            Fault::InvalidInput(message) => Error::InvalidInput(message),
            Fault::Corrupt { what, reason } => Error::Other(format!("{what} is corrupt: {reason}")),
        }
    }
}

impl From<Fault> for StoreError {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Conflict {
                session,
                expected,
                actual,
            } => Self::Conflict {
                session,
                expected,
                actual,
            },
            Fault::SessionNotFound(session) => Self::SessionNotFound(session),
            Fault::InvalidInput(message) => Self::InvalidInput(message),
            fault => Self::Failure(fault.to_string()),
        }
    }
}

fn encode<T: Serialize>(value: &T, what: &str) -> std::result::Result<String, Fault> {
    serde_json::to_string(value).map_err(|error| Fault::Corrupt {
        what: what.to_owned(),
        reason: error.to_string(),
    })
}

fn decode<T: serde::de::DeserializeOwned>(text: &str, what: &str) -> std::result::Result<T, Fault> {
    serde_json::from_str(text).map_err(|error| Fault::Corrupt {
        what: what.to_owned(),
        reason: error.to_string(),
    })
}

/// A session as stored.
fn encode_session(session: &Session) -> std::result::Result<String, Fault> {
    encode(session, "session")
}

/// A session as stored: either a bare session or a legacy envelope from when
/// grants were stored beside the session.
#[derive(Deserialize)]
struct SessionEnvelope {
    session: Session,
}

fn decode_session(text: &str) -> std::result::Result<Session, Fault> {
    if let Ok(envelope) = decode::<SessionEnvelope>(text, "session envelope") {
        return Ok(envelope.session);
    }
    decode::<Session>(text, "session")
}

/// The transport shape of a stored request row.
///
/// The event that carries telemetry is on the wire, so it holds the wire's
/// record; the store keeps this crate's row, with a parsed timestamp and a
/// status the database can query. One conversion, in one place, keeps the two
/// from drifting.
impl From<&RequestRecord> for norte_code_wire::TelemetryRecord {
    fn from(row: &RequestRecord) -> Self {
        Self {
            id: row.id.clone(),
            session: row.session.clone(),
            norte_session: row.norte_session.clone(),
            turn: row.turn,
            provider: row.provider.clone(),
            model: row.model.clone(),
            endpoint: row.endpoint.clone(),
            started_at: row.started_at.to_rfc3339(),
            duration_ms: row.duration_ms,
            first_token_ms: row.first_token_ms,
            first_text_ms: row.first_text_ms,
            last_token_ms: row.last_token_ms,
            http_status: row.http_status,
            retry_count: row.retry_count,
            stream_chunk_count: row.stream_chunk_count,
            max_inter_chunk_gap_ms: row.max_inter_chunk_gap_ms,
            resolved_model: row.resolved_model.clone(),
            input_tokens: row.input_tokens,
            output_tokens: row.output_tokens,
            reasoning_tokens: row.reasoning_tokens,
            cache_read_tokens: row.cache_read_tokens,
            cache_write_tokens: row.cache_write_tokens,
            estimated_input_tokens: row.estimated_input_tokens,
            cache_hit: row.cache_hit,
            tool_calls: row.tool_calls.clone(),
            reasoning: row.reasoning.clone(),
            sandbox: row.sandbox,
            sandbox_network: row.sandbox_network,
            params: row.params.clone(),
            extensions: row.extensions.clone(),
            metadata: row.metadata.clone(),
            cost_usd: row.cost_usd,
            finish_reason: row.finish_reason.clone(),
            status: match row.status {
                RequestStatus::Ok => norte_code_wire::RequestStatus::Ok,
                RequestStatus::Error => norte_code_wire::RequestStatus::Error,
                RequestStatus::Cancelled => norte_code_wire::RequestStatus::Cancelled,
                RequestStatus::Reconstructed => norte_code_wire::RequestStatus::Reconstructed,
            },
            error: row.error.clone(),
            error_kind: row.error_kind.clone(),
            retry_after_ms: row.retry_after_ms,
        }
    }
}

/// Reads a wire record back into the row a report summarizes.
///
/// # Errors
///
/// Returns the parse error when `started_at` is not RFC 3339: a report built
/// on a guessed timestamp is worse than one that says the row is unreadable.
impl TryFrom<norte_code_wire::TelemetryRecord> for RequestRecord {
    type Error = chrono::ParseError;

    fn try_from(
        record: norte_code_wire::TelemetryRecord,
    ) -> std::result::Result<Self, Self::Error> {
        Ok(Self {
            id: record.id,
            session: record.session,
            norte_session: record.norte_session,
            turn: record.turn,
            provider: record.provider,
            model: record.model,
            endpoint: record.endpoint,
            started_at: chrono::DateTime::parse_from_rfc3339(&record.started_at)?
                .with_timezone(&chrono::Utc),
            duration_ms: record.duration_ms,
            first_token_ms: record.first_token_ms,
            first_text_ms: record.first_text_ms,
            last_token_ms: record.last_token_ms,
            http_status: record.http_status,
            retry_count: record.retry_count,
            stream_chunk_count: record.stream_chunk_count,
            max_inter_chunk_gap_ms: record.max_inter_chunk_gap_ms,
            resolved_model: record.resolved_model,
            input_tokens: record.input_tokens,
            output_tokens: record.output_tokens,
            reasoning_tokens: record.reasoning_tokens,
            cache_read_tokens: record.cache_read_tokens,
            cache_write_tokens: record.cache_write_tokens,
            estimated_input_tokens: record.estimated_input_tokens,
            cache_hit: record.cache_hit,
            tool_calls: record.tool_calls,
            reasoning: record.reasoning,
            sandbox: record.sandbox,
            sandbox_network: record.sandbox_network,
            params: record.params,
            extensions: record.extensions,
            metadata: record.metadata,
            cost_usd: record.cost_usd,
            finish_reason: record.finish_reason,
            status: match record.status {
                norte_code_wire::RequestStatus::Ok => RequestStatus::Ok,
                norte_code_wire::RequestStatus::Error => RequestStatus::Error,
                norte_code_wire::RequestStatus::Cancelled => RequestStatus::Cancelled,
                norte_code_wire::RequestStatus::Reconstructed => RequestStatus::Reconstructed,
            },
            error: record.error,
            error_kind: record.error_kind,
            retry_after_ms: record.retry_after_ms,
        })
    }
}

/// The columns a request row selects.
fn request_columns() -> &'static str {
    "id, session, norte_session, turn, provider, model, endpoint, started_at, duration_ms, first_token_ms, first_text_ms, last_token_ms, http_status, retry_count, stream_chunk_count, max_inter_chunk_gap_ms, resolved_model, input_tokens, output_tokens, reasoning_tokens, cache_read_tokens, cache_write_tokens, estimated_input_tokens, cache_hit, tool_calls, reasoning, params, extensions, metadata, cost_usd, finish_reason, status, error, error_kind, retry_after_ms, sandbox, sandbox_network"
}

/// Whether a record passes one filter.
fn keeps(record: &RequestRecord, filter: &norte_code_wire::request_query::Filter) -> bool {
    use norte_code_wire::request_query::Match;
    let text = field_text(record, &filter.column);
    let number = field_number(record, &filter.column);
    match &filter.match_ {
        Match::Eq(value) => text.as_deref() == Some(value.as_str()) || number == value.parse().ok(),
        Match::Prefix(value) => text.as_deref().is_some_and(|text| text.starts_with(value)),
        Match::Contains(value) => text.as_deref().is_some_and(|text| text.contains(value)),
        Match::Min(value) => match (number, value.parse::<f64>()) {
            (Some(number), Ok(bound)) => number >= bound,
            _ => text.as_deref().is_some_and(|text| text >= value.as_str()),
        },
        Match::Max(value) => match (number, value.parse::<f64>()) {
            (Some(number), Ok(bound)) => number <= bound,
            _ => text.as_deref().is_some_and(|text| text <= value.as_str()),
        },
        Match::In(values) => {
            text.as_deref()
                .is_some_and(|text| values.iter().any(|value| value == text))
                || number.is_some_and(|number| {
                    values
                        .iter()
                        .any(|value| value.parse::<f64>() == Ok(number))
                })
        }
        Match::Null => text.is_none() && number.is_none(),
        Match::NotNull => text.is_some() || number.is_some(),
    }
}

/// The text value of one column, when it has one.
fn field_text(record: &RequestRecord, column: &str) -> Option<String> {
    Some(match column {
        "id" => record.id.clone(),
        "session" => record.session.clone(),
        "norte_session" => record.norte_session.clone(),
        "turn" => record.turn.to_string(),
        "provider" => record.provider.clone(),
        "model" => record.model.clone(),
        "endpoint" => record.endpoint.clone()?,
        "started_at" => record.started_at.to_rfc3339(),
        "duration_ms" => record.duration_ms.to_string(),
        "first_token_ms" => record.first_token_ms?.to_string(),
        "first_text_ms" => record.first_text_ms?.to_string(),
        "last_token_ms" => record.last_token_ms?.to_string(),
        "http_status" => record.http_status?.to_string(),
        "retry_count" => record.retry_count?.to_string(),
        "stream_chunk_count" => record.stream_chunk_count?.to_string(),
        "max_inter_chunk_gap_ms" => record.max_inter_chunk_gap_ms?.to_string(),
        "resolved_model" => record.resolved_model.clone()?,
        "input_tokens" => record.input_tokens?.to_string(),
        "output_tokens" => record.output_tokens?.to_string(),
        "reasoning_tokens" => record.reasoning_tokens?.to_string(),
        "cache_read_tokens" => record.cache_read_tokens?.to_string(),
        "cache_write_tokens" => record.cache_write_tokens?.to_string(),
        "estimated_input_tokens" => record.estimated_input_tokens?.to_string(),
        "cache_hit" => record.cache_hit.to_string(),
        "tool_calls" => record.tool_calls.join(","),
        "reasoning" => record.reasoning.clone()?,
        "params" => record.params.to_string(),
        "extensions" => record.extensions.to_string(),
        "metadata" => record.metadata.to_string(),
        "cost_usd" => record.cost_usd?.to_string(),
        "finish_reason" => record.finish_reason.clone()?,
        "status" => record.status.to_string(),
        "error" => record.error.clone()?,
        "error_kind" => record.error_kind.clone()?,
        "retry_after_ms" => record.retry_after_ms?.to_string(),
        "sandbox" => record.sandbox.to_string(),
        "sandbox_network" => record.sandbox_network.to_string(),
        _ => return None,
    })
}

/// The numeric value of one column, when it is a number.
#[allow(clippy::cast_precision_loss)]
fn field_number(record: &RequestRecord, column: &str) -> Option<f64> {
    match column {
        "turn" => Some(record.turn as f64),
        "duration_ms" => Some(record.duration_ms as f64),
        "first_token_ms" => record.first_token_ms.map(|value| value as f64),
        "first_text_ms" => record.first_text_ms.map(|value| value as f64),
        "last_token_ms" => record.last_token_ms.map(|value| value as f64),
        "http_status" => record.http_status.map(f64::from),
        "retry_count" => record.retry_count.map(f64::from),
        "stream_chunk_count" => record.stream_chunk_count.map(|value| value as f64),
        "max_inter_chunk_gap_ms" => record.max_inter_chunk_gap_ms.map(|value| value as f64),
        "input_tokens" => record.input_tokens.map(|value| value as f64),
        "output_tokens" => record.output_tokens.map(|value| value as f64),
        "reasoning_tokens" => record.reasoning_tokens.map(|value| value as f64),
        "cache_read_tokens" => record.cache_read_tokens.map(|value| value as f64),
        "cache_write_tokens" => record.cache_write_tokens.map(|value| value as f64),
        "estimated_input_tokens" => record.estimated_input_tokens.map(|value| value as f64),
        "cache_hit" => Some(f64::from(u8::from(record.cache_hit))),
        "cost_usd" => record.cost_usd,
        "retry_after_ms" => record.retry_after_ms.map(|value| value as f64),
        "sandbox" => Some(f64::from(u8::from(record.sandbox))),
        "sandbox_network" => Some(f64::from(u8::from(record.sandbox_network))),
        _ => None,
    }
}

/// Orders two records by one rule.
fn compare(
    left: &RequestRecord,
    right: &RequestRecord,
    rule: &norte_code_wire::request_query::Order,
) -> std::cmp::Ordering {
    let order = match (
        field_number(left, &rule.column),
        field_number(right, &rule.column),
    ) {
        (Some(left), Some(right)) => left
            .partial_cmp(&right)
            .unwrap_or(std::cmp::Ordering::Equal),
        _ => match (
            field_text(left, &rule.column),
            field_text(right, &rule.column),
        ) {
            (Some(left), Some(right)) => left.cmp(&right),
            (Some(_), None) => std::cmp::Ordering::Greater,
            (None, Some(_)) => std::cmp::Ordering::Less,
            (None, None) => std::cmp::Ordering::Equal,
        },
    };
    if rule.descending {
        order.reverse()
    } else {
        order
    }
}

#[allow(clippy::too_many_lines)]
#[cfg(test)]
#[path = "../tests/unit/sqlite.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/sqlite_round_trip.rs"]
mod round_trip_tests;

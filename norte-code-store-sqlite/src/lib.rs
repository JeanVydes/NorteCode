//! A `SQLite` [`norte_code_protocol::Store`] and [`norte::BlobStore`] for Norte Code.
//!
//! Implements Norte's durability contract with compare-and-swap on the session
//! version and one transaction per commit, and adds Norte Code's own tables
//! (logical sessions, settings and blobs). It passes Norte's
//! `store_conformance` test suite.
//!
//! The connection is a single `SeaORM` pool member: `SQLite` allows one writer,
//! so a pool of writers would only turn lock contention into `database is
//! locked` errors. WAL lets readers proceed while that writer works, but the
//! pool is still one connection, so operations wait for each other.

#![forbid(unsafe_code)]

use std::ops::AsyncFnOnce;
use std::path::Path;

use async_trait::async_trait;
use chrono::Utc;
use norte::{BlobId, BlobStore, CallId, Error, NodeId, Result, SessionId};
use norte_code_protocol::costs::CostRecord;
use norte_code_protocol::directory::{PendingEffect, SessionDirectory, StoredSession};
use norte_code_protocol::request_query::RequestQuerySql;
use norte_code_protocol::request_record::{RequestRecord, RequestStatus};
use norte_code_protocol::store::{Commit, Node, Session, Store, StoreError, StoreResult};

use serde::{Deserialize, Serialize};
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

mod blobs;
pub mod entity;
mod graph;
mod replay;
mod telemetry;
mod uploads_entity;
mod uploads_sqlite;

pub mod schema;

use schema as assets;

pub use replay::SqliteReplayJournal;
pub use uploads_sqlite::{SqliteUploadIndex, UploadRow};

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
    /// The upload index over this store's connection.
    ///
    /// It shares the connection on purpose: an upload, the session row it
    /// belongs to and the blob it points at are then one transaction over one
    /// file instead of a second connection racing the first.
    #[must_use]
    pub fn uploads(&self) -> SqliteUploadIndex {
        SqliteUploadIndex::open(self.connection())
    }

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
        connection.execute_unprepared(assets::REPLAY_TABLE).await?;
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

    /// The database connection, shared by every port this store serves.
    fn connection(&self) -> sea_orm::DatabaseConnection {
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

/// One closed-set value as the JSON text its column holds.
fn encode_text<T: Serialize>(value: &T) -> std::result::Result<String, Fault> {
    encode(value, "column value")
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

/// The columns a request row selects.
fn request_columns() -> &'static str {
    "id, session, norte_session, turn, provider, model, endpoint, started_at, duration_ms, first_token_ms, first_text_ms, last_token_ms, http_status, retry_count, stream_chunk_count, max_inter_chunk_gap_ms, resolved_model, input_tokens, output_tokens, reasoning_tokens, cache_read_tokens, cache_write_tokens, estimated_input_tokens, cache_hit, tool_calls, reasoning, params, extensions, metadata, cost_usd, finish_reason, status, error, error_kind, retry_after_ms, sandbox, sandbox_network"
}

#[allow(clippy::too_many_lines)]
#[cfg(test)]
#[path = "../tests/unit/replay.rs"]
mod replay_tests;

#[cfg(test)]
#[path = "../tests/unit/store.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/flows/session_storage.rs"]
mod round_trip_tests;

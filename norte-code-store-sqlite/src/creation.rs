//! Domain receipt before a session stream exists. The RAEP bootstrap registry
//! is process-local. Never infer a creation from an attachment or an input.
use crate::{
    Commit, SqliteError, SqliteStore, StoredSession, directory, entity::logical_sessions, graph,
    ownership::JOURNAL_MARKER,
};
use norte_code_core::directory::{
    CreateSessionError as Error, SessionCreation, SessionCreationResult as Outcome,
    SessionCreationStore,
};
use norte_code_wire::SessionKey;
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseTransaction, DbErr, EntityTrait,
    SqliteTransactionMode, Statement, TransactionOptions, TransactionTrait, Value,
};

const TABLE: &str = "CREATE TABLE session_creations_v1 (
    issuer TEXT NOT NULL,
    profile TEXT NOT NULL,
    invocation TEXT NOT NULL,
    fingerprint BLOB NOT NULL CHECK(length(fingerprint)=32),
    logical_key TEXT UNIQUE REFERENCES logical_sessions(key) ON DELETE SET NULL,
    PRIMARY KEY(issuer, profile, invocation)
) STRICT";

// No clock-based expiry: an old invocation must never silently become a
// new effect. Deleted roots leave a charged tombstone, not a reusable key.

/// Local admission policy, unrelated to wire replay or journal capacity.
/// A smaller policy on restart cannot invalidate an existing receipt.
#[derive(Debug, Clone, Copy)]
pub struct SessionCreationLimits {
    per_issuer: u32,
    total: u32,
}

impl Default for SessionCreationLimits {
    fn default() -> Self {
        Self {
            per_issuer: 16_384,
            total: 65_536,
        }
    }
}

impl SessionCreationLimits {
    /// Reject zero, inverted limits and scans beyond one million records.
    #[must_use]
    pub fn new(per_issuer: u32, total: u32) -> Option<Self> {
        (per_issuer > 0 && per_issuer <= total && total <= 1_000_000)
            .then_some(Self { per_issuer, total })
    }

    async fn admit(self, tx: &DatabaseTransaction, issuer: &str) -> Result<(), Error> {
        // The primary key starts with issuer. Both probes stop at the
        // configured threshold and include deleted-session tombstones.
        let offset = |limit: u32| limit.checked_sub(1).map(i64::from).ok_or(Error::Capacity);
        let full = tx.query_one_raw(sql(
            "SELECT 1 WHERE EXISTS (SELECT 1 FROM session_creations_v1 WHERE issuer=? LIMIT 1 OFFSET ?)
             OR EXISTS (SELECT 1 FROM session_creations_v1 LIMIT 1 OFFSET ?)",
            [issuer.into(), offset(self.per_issuer)?.into(), offset(self.total)?.into()],
        )).await.map_err(unknown)?;
        if full.is_some() {
            return Err(Error::Capacity);
        }
        Ok(())
    }
}

pub(super) async fn initialize(db: &impl ConnectionTrait) -> Result<(), DbErr> {
    db.execute_unprepared(TABLE).await?;
    Ok(())
}

fn sql(query: &str, values: impl IntoIterator<Item = Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Sqlite, query, values)
}

async fn verify(db: &impl ConnectionTrait) -> Result<(), DbErr> {
    db.query_one_raw(sql(
        "SELECT 1 FROM main.sqlite_schema WHERE type='table' AND name='session_creations_v1'
         AND sql=? AND EXISTS (SELECT 1 FROM main.settings WHERE key=?)
         AND (SELECT foreign_keys FROM pragma_foreign_keys)=1",
        [TABLE.into(), JOURNAL_MARKER.into()],
    ))
    .await?
    .ok_or_else(|| DbErr::Custom("session creation unavailable".into()))?;
    Ok(())
}

impl SqliteStore {
    /// Set local receipt budgets before sharing this store with the runtime.
    #[must_use]
    pub fn with_session_creation_limits(mut self, limits: SessionCreationLimits) -> Self {
        self.creation_limits = limits;
        self
    }

    /// Check the exclusive root's creation schema after journal validation.
    /// Does not create or migrate anything.
    ///
    /// # Errors
    /// Refuses shared stores, legacy roots, and missing or incompatible metadata.
    pub async fn verify_session_creation(&self) -> Result<(), SqliteError> {
        if !self.ownership.can_open_journal() {
            return Err(DbErr::Custom("exclusive owner required".into()).into());
        }
        verify(&self.db).await?;
        Ok(())
    }
}

fn unknown<T>(_: T) -> Error {
    Error::OutcomeUnknown
}

fn validate(c: &SessionCreation, s: &StoredSession, graph: &Commit) -> Result<(), Error> {
    let [root] = graph.nodes.as_slice() else {
        return Err(Error::Denied);
    };
    if [&c.issuer, &c.profile, &c.invocation, &s.key]
        .iter()
        .any(|part| part.trim().is_empty() || part.len() > 512)
        || s.compacted_from.is_some()
        || !s.phase.is_idle()
        || !s.stats.as_ref().is_some_and(|stats| {
            stats.agent_profile.as_ref() == Some(&c.profile)
                && stats.parent_client.is_none()
                && stats.depth == 0
        })
        || s.norte != graph.session_id
        || graph.expected_version.is_some()
        || root.parent.is_some()
        || graph.head != Some(root.id)
        || graph.turn != 0
        || !graph.phase.is_idle()
    {
        return Err(Error::Denied);
    }
    graph.validate().map_err(|_| Error::Denied)
}

async fn lookup(
    tx: &DatabaseTransaction,
    c: &SessionCreation,
) -> Result<Option<SessionKey>, Error> {
    let row = tx.query_one_raw(sql(
        "SELECT r.logical_key, r.fingerprint, o.owner, json_extract(l.stats,'$.agent_profile') AS profile, s.id
         FROM session_creations_v1 r
         LEFT JOIN logical_sessions l ON l.key=r.logical_key
         LEFT JOIN sessions s ON s.id=l.norte
         LEFT JOIN raep_session_owners o ON o.session_id=r.logical_key
         WHERE r.issuer=? AND r.profile=? AND r.invocation=?",
        [&c.issuer, &c.profile, &c.invocation].map(|v| v.as_str().into()),
    )).await.map_err(unknown)?;
    let Some(row) = row else { return Ok(None) };
    if row.try_get::<Vec<u8>>("", "fingerprint").map_err(unknown)? != c.fingerprint {
        return Err(Error::Conflict);
    }
    if row.try_get::<String>("", "owner").map_err(unknown)? != c.issuer
        || row.try_get::<String>("", "profile").map_err(unknown)? != c.profile
        || row.try_get::<String>("", "id").map_err(unknown)?.is_empty()
    {
        return Err(Error::OutcomeUnknown);
    }
    Ok(Some(SessionKey::new(
        row.try_get::<String>("", "logical_key").map_err(unknown)?,
    )))
}

#[async_trait::async_trait]
impl SessionCreationStore for SqliteStore {
    async fn create_owned_session(
        &self,
        creation: &SessionCreation,
        session: &StoredSession,
        graph: Commit,
    ) -> Result<Outcome, Error> {
        if !self.ownership.can_open_journal() {
            return Err(Error::Denied);
        }
        validate(creation, session, &graph)?;
        let tx = self
            .db
            .begin_with_options(TransactionOptions {
                sqlite_transaction_mode: Some(SqliteTransactionMode::Immediate),
                ..TransactionOptions::default()
            })
            .await
            .map_err(unknown)?;
        verify(&tx).await.map_err(unknown)?;
        if let Some(key) = lookup(&tx, creation).await? {
            tx.commit().await.map_err(unknown)?;
            return Ok(Outcome::Existing(key));
        }
        self.creation_limits.admit(&tx, &creation.issuer).await?;
        graph::commit_session(&tx, graph, session.norte)
            .await
            .map_err(unknown)?;
        // Unlike a normal directory update this path may never upsert.
        logical_sessions::Entity::insert(directory::logical_row(session.clone()).map_err(unknown)?)
            .exec(&tx)
            .await
            .map_err(unknown)?;
        tx.execute_raw(sql(
            "INSERT INTO raep_session_owners(session_id, owner) VALUES(?, ?)",
            [session.key.as_str().into(), creation.issuer.as_str().into()],
        ))
        .await
        .map_err(unknown)?;
        tx.execute_raw(sql(
            "INSERT INTO session_creations_v1(issuer, profile, invocation, fingerprint, logical_key)
             VALUES(?, ?, ?, ?, ?)",
            [creation.issuer.as_str().into(), creation.profile.as_str().into(),
             creation.invocation.as_str().into(), creation.fingerprint.to_vec().into(),
             session.key.as_str().into()],
        )).await.map_err(unknown)?;
        // Even a statement ignored by a local trigger must not publish a
        // graph without its exact logical identity and ownership receipt.
        if lookup(&tx, creation)
            .await?
            .as_ref()
            .map(SessionKey::as_str)
            != Some(session.key.as_str())
        {
            return Err(Error::OutcomeUnknown);
        }
        tx.commit().await.map_err(unknown)?;
        Ok(Outcome::Created)
    }
}

#[cfg(test)]
#[path = "../tests/unit/creation.rs"]
mod tests;

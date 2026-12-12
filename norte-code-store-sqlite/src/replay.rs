//! The replay journal kept in the session database.

use async_trait::async_trait;
use norte_code_core::replay::{ReplayError, ReplayFrame, ReplayJournal, ReplayWindow};
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement, TransactionTrait};

use crate::SqliteStore;

/// A replay journal that keeps each session's frames in one table.
///
/// It shares the store's connection, so a frame and the session it belongs to
/// are written under the same transaction and the same pragmas.
#[derive(Debug)]
pub struct SqliteReplayJournal {
    db: DatabaseConnection,
    max_bytes: u64,
}

impl SqliteReplayJournal {
    /// A journal over `db`, keeping at most `max_bytes` per session.
    #[must_use]
    pub fn open(db: DatabaseConnection, max_bytes: u64) -> Self {
        Self {
            db,
            max_bytes: max_bytes.max(1),
        }
    }
}

#[async_trait]
impl ReplayJournal for SqliteReplayJournal {
    async fn append(&self, frame: &ReplayFrame) -> Result<(), ReplayError> {
        if frame.session.is_empty() {
            return Ok(());
        }
        let body = serde_json::to_string(&frame.envelope)?;
        let db = self.db.begin().await.map_err(index_of)?;
        let backend = db.get_database_backend();
        let seq = frame
            .seq()
            .map(i64::try_from)
            .transpose()
            .map_err(index_of)?;
        db.execute_raw(Statement::from_sql_and_values(
            backend,
            "INSERT INTO replay_frames (session_id, seq, frame) VALUES (?1, ?2, ?3)",
            [frame.session.as_str().into(), seq.into(), body.into()],
        ))
        .await
        .map_err(index_of)?;
        // A single transaction covers the append, byte accounting, and eviction.
        let cap = i64::try_from(self.max_bytes).unwrap_or(i64::MAX);
        loop {
            let trimmed = db.execute_raw(Statement::from_sql_and_values(
                backend,
                "DELETE FROM replay_frames WHERE rowid = CASE
                    WHEN EXISTS (SELECT 1 FROM replay_usage WHERE session_id = ?1 AND bytes > ?2)
                    THEN (SELECT rowid FROM replay_frames WHERE session_id = ?1 ORDER BY rowid LIMIT 1)
                 END",
                [frame.session.as_str().into(), cap.into()],
            )).await.map_err(index_of)?;
            if trimmed.rows_affected() == 0 {
                return db.commit().await.map_err(index_of);
            }
        }
    }

    async fn after_bounded(
        &self,
        session: &str,
        after: u64,
        limit: std::num::NonZeroUsize,
    ) -> Result<ReplayWindow, ReplayError> {
        let cursor = i64::try_from(after).unwrap_or(i64::MAX);
        // Read the truncation boundary and the suffix from the same snapshot.
        let rows = self
            .db
            .query_all_raw(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                "WITH page AS (
                  SELECT seq, rowid, frame FROM replay_frames
                  WHERE session_id = ?1 AND seq > ?2 ORDER BY seq, rowid LIMIT ?3
             )
             SELECT head.first_seq, page.frame FROM (
                 SELECT (SELECT seq FROM replay_frames WHERE session_id = ?1
                     AND seq IS NOT NULL ORDER BY rowid LIMIT 1) AS first_seq
             ) head LEFT JOIN page ON TRUE ORDER BY page.seq, page.rowid",
                [
                    session.into(),
                    cursor.into(),
                    i64::try_from(limit.get()).unwrap_or(i64::MAX).into(),
                ],
            ))
            .await
            .map_err(index_of)?;
        let mut frames = Vec::new();
        let mut truncated = false;
        for row in rows {
            let first: Option<i64> = row.try_get_by_index(0).map_err(index_of)?;
            truncated = first
                .and_then(|seq| u64::try_from(seq).ok())
                .is_some_and(|first| after.saturating_add(1) < first);
            let body: Option<String> = row.try_get_by_index(1).map_err(index_of)?;
            if let Some(body) = body {
                frames.push(ReplayFrame {
                    session: session.to_owned(),
                    envelope: serde_json::from_str(&body)?,
                });
            }
        }
        let to_seq = frames.last().and_then(ReplayFrame::seq).unwrap_or(after);
        Ok(ReplayWindow {
            frames,
            meta: norte_code_wire::ReplayMeta::after(after, to_seq, truncated),
        })
    }

    async fn last_seq(&self, session: &str) -> Result<Option<u64>, ReplayError> {
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                "SELECT max(seq) FROM replay_frames WHERE session_id = ?1",
                [session.to_owned().into()],
            ))
            .await
            .map_err(index_of)?;
        let seq: Option<i64> = match row {
            Some(row) => row.try_get_by_index(0).map_err(index_of)?,
            None => None,
        };
        Ok(seq.and_then(|seq| u64::try_from(seq).ok()))
    }

    async fn total(&self) -> Result<(u64, u64), ReplayError> {
        let row = self
            .db
            .query_one_raw(Statement::from_string(
                self.db.get_database_backend(),
                "SELECT count(*), coalesce(sum(length(CAST(frame AS BLOB))), 0) FROM replay_frames"
                    .to_owned(),
            ))
            .await
            .map_err(index_of)?;
        let Some(row) = row else {
            return Ok((0, 0));
        };
        let frames: i64 = row.try_get_by_index(0).map_err(index_of)?;
        let bytes: i64 = row.try_get_by_index(1).map_err(index_of)?;
        Ok((
            u64::try_from(frames).unwrap_or_default(),
            u64::try_from(bytes).unwrap_or_default(),
        ))
    }

    async fn remove(&self, session: &str) -> Result<(), ReplayError> {
        self.db
            .execute_raw(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                "DELETE FROM replay_frames WHERE session_id = ?1",
                [session.to_owned().into()],
            ))
            .await
            .map_err(index_of)?;
        Ok(())
    }

    async fn clear(&self) -> Result<(), ReplayError> {
        self.db
            .execute_raw(Statement::from_string(
                self.db.get_database_backend(),
                "DELETE FROM replay_frames".to_owned(),
            ))
            .await
            .map_err(index_of)?;
        Ok(())
    }
}

impl SqliteStore {
    /// The replay journal over this store's connection.
    #[must_use]
    pub fn replay(&self, max_bytes: u64) -> SqliteReplayJournal {
        SqliteReplayJournal::open(self.connection(), max_bytes)
    }
}

/// Maps a backend failure onto the journal's error.
fn index_of(error: impl std::fmt::Display) -> ReplayError {
    ReplayError::Backend(error.to_string())
}

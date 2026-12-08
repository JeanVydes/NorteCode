//! The replay journal kept in the session database.

use std::collections::VecDeque;

use async_trait::async_trait;
use norte_code_protocol::replay::{ReplayError, ReplayFrame, ReplayJournal, ReplayWindow};
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};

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

    /// The bytes one session's frames occupy.
    async fn size(&self, session: &str) -> Result<u64, ReplayError> {
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                "SELECT coalesce(sum(length(frame)), 0) FROM replay_frames WHERE session_id = ?1",
                [session.to_owned().into()],
            ))
            .await
            .map_err(index_of)?;
        let total: i64 = match row {
            Some(row) => row.try_get_by_index(0).map_err(index_of)?,
            None => 0,
        };
        Ok(u64::try_from(total).unwrap_or_default())
    }
}

#[async_trait]
impl ReplayJournal for SqliteReplayJournal {
    async fn append(&self, frame: &ReplayFrame) -> Result<(), ReplayError> {
        if frame.session.is_empty() {
            return Ok(());
        }
        let body = serde_json::to_string(&frame.envelope)?;
        self.db
            .execute_raw(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                "INSERT OR REPLACE INTO replay_frames (session_id, seq, frame) VALUES (?1, ?2, ?3)",
                [
                    frame.session.clone().into(),
                    frame
                        .seq()
                        .map(i64::try_from)
                        .transpose()
                        .ok()
                        .flatten()
                        .into(),
                    body.clone().into(),
                ],
            ))
            .await
            .map_err(index_of)?;
        // Trim the oldest frames of this session until it fits the cap.
        while self.size(&frame.session).await? > self.max_bytes {
            let oldest = self
                .db
                .query_one_raw(Statement::from_sql_and_values(
                    self.db.get_database_backend(),
                    "SELECT rowid FROM replay_frames WHERE session_id = ?1 ORDER BY rowid LIMIT 1",
                    [frame.session.clone().into()],
                ))
                .await
                .map_err(index_of)?;
            let Some(row) = oldest else { break };
            let rowid: i64 = row.try_get_by_index(0).map_err(index_of)?;
            self.db
                .execute_raw(Statement::from_sql_and_values(
                    self.db.get_database_backend(),
                    "DELETE FROM replay_frames WHERE rowid = ?1",
                    [rowid.into()],
                ))
                .await
                .map_err(index_of)?;
        }
        Ok(())
    }

    async fn after(&self, session: &str, after: u64) -> Result<ReplayWindow, ReplayError> {
        let after = i64::try_from(after).unwrap_or(i64::MAX);
        let rows = self
            .db
            .query_all_raw(Statement::from_sql_and_values(
                self.db.get_database_backend(),
                "SELECT seq, frame FROM replay_frames WHERE session_id = ?1 ORDER BY rowid",
                [session.to_owned().into()],
            ))
            .await
            .map_err(index_of)?;
        let mut frames = VecDeque::new();
        let mut first_seq = None;
        for row in rows {
            let seq: Option<i64> = row.try_get_by_index(0).map_err(index_of)?;
            let body: String = row.try_get_by_index(1).map_err(index_of)?;
            let Ok(envelope) = serde_json::from_str(&body) else {
                continue;
            };
            if let Some(seq) = seq {
                first_seq.get_or_insert(seq);
            }
            frames.push_back(ReplayFrame {
                session: session.to_owned(),
                envelope,
            });
        }
        let truncated = first_seq.is_some_and(|first| after.saturating_add(1) < first);
        let kept: Vec<ReplayFrame> = frames
            .into_iter()
            .filter(|frame| {
                frame
                    .seq()
                    .is_some_and(|seq| i64::try_from(seq).unwrap_or(i64::MAX) > after)
            })
            .collect();
        let to_seq = kept
            .last()
            .and_then(ReplayFrame::seq)
            .unwrap_or(u64::try_from(after).unwrap_or_default());
        Ok(ReplayWindow {
            frames: kept,
            meta: norte_code_protocol::replay::window_meta(
                u64::try_from(after).unwrap_or_default(),
                to_seq,
                truncated,
            ),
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
                "SELECT count(*), coalesce(sum(length(frame)), 0) FROM replay_frames".to_owned(),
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

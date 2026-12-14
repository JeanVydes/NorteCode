//! SQLite session directory and transactional cleanup.
use super::telemetry::parse_time;
use super::{
    Error, Fault, Result, SessionDirectory, SqliteStore, StoredSession, async_trait, decode, encode,
};
use crate::entity::{logical_sessions, session_compactions};
use crate::schema as assets;
use sea_orm::sea_query::OnConflict;
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder, Set};

#[async_trait]
impl SessionDirectory for SqliteStore {
    async fn sessions(&self) -> Result<Vec<StoredSession>> {
        let rows = logical_sessions::Entity::find()
            .order_by_desc(logical_sessions::Column::CreatedAt)
            .all(&self.db)
            .await
            .map_err(Fault::from)?;
        rows.into_iter()
            .map(|row| {
                let phase = row.phase().map_err(|error| {
                    Error::from(Fault::Corrupt {
                        what: "stored session phase".to_owned(),
                        reason: error.to_string(),
                    })
                })?;
                let extra: StoredSession = decode(&row.data, "stored session")?;
                Ok(StoredSession {
                    key: row.key,
                    norte: row.norte.parse()?,
                    title: row.title,
                    title_source: extra.title_source,
                    provider: row.provider,
                    model: row.model,
                    created_at: parse_time(&row.created_at, "stored session")
                        .map_err(Error::from)?,
                    phase,
                    stats: decode(&row.stats, "session stats")?,
                    denied_tools: extra.denied_tools,
                    allowed_tools: extra.allowed_tools,
                    compacted_from: extra.compacted_from,
                    workdir: extra.workdir,
                })
            })
            .collect()
    }

    async fn save_session(&self, session: &StoredSession) -> Result<()> {
        let session = session.clone();
        self.transact_async(async |transaction| {
            let session = session.clone();
            if let Some(old) = session.compacted_from {
                session_compactions::Entity::insert(session_compactions::ActiveModel {
                    session_id: Set(session.norte.to_string()),
                    previous_session_id: Set(old.to_string()),
                })
                .on_conflict(OnConflict::new().do_nothing().to_owned())
                .exec(transaction)
                .await
                .map(|_| ())
                .or_else(|error| match error {
                    // `do nothing` reports no rows when the pair is already
                    // recorded, which is the point of the insert.
                    sea_orm::DbErr::RecordNotInserted => Ok(()),
                    error => Err(Fault::from(error)),
                })?;
            }
            logical_sessions::Entity::insert(logical_row(session)?)
                .on_conflict(
                    OnConflict::column(logical_sessions::Column::Key)
                        .update_columns([
                            logical_sessions::Column::Norte,
                            logical_sessions::Column::Title,
                            logical_sessions::Column::Provider,
                            logical_sessions::Column::Model,
                            logical_sessions::Column::CreatedAt,
                            logical_sessions::Column::Phase,
                            logical_sessions::Column::Stats,
                            logical_sessions::Column::Data,
                        ])
                        .to_owned(),
                )
                .exec(transaction)
                .await
                .map(|_| ())
                .or_else(|error| match error {
                    // The update changed nothing because the row already held
                    // these values, which is not a failure.
                    sea_orm::DbErr::RecordNotInserted => Ok(()),
                    error => Err(Fault::from(error)),
                })?;
            Ok(())
        })
        .await
    }

    async fn delete_session(&self, key: &str) -> Result<()> {
        let key = key.to_owned();
        // The delete recurses through JSON columns, which is raw SQL.
        self.transact_async(async |transaction| {
            assets::delete_session(transaction, &key)
                .await
                .map_err(Fault::from)
        })
        .await
    }

    async fn clear_data(&self) -> Result<()> {
        self.transact_async(async |transaction| {
            transaction
                .execute_unprepared(
                    "DROP TABLE IF EXISTS questions;
                     DELETE FROM effects;
                     DELETE FROM costs;
                     DELETE FROM requests;
                     DELETE FROM logical_sessions;
                     DELETE FROM sessions;
                     DELETE FROM session_compactions;
                     DELETE FROM raep_session_owners;
                     DELETE FROM nodes;
                     DELETE FROM raep_uploads;
                     DELETE FROM raep_global_artifacts;
                     DELETE FROM blobs;",
                )
                .await
                .map_err(Fault::from)?;
            Ok(())
        })
        .await
    }

    async fn repair_interrupted(&self) -> Result<usize> {
        let result = logical_sessions::Entity::update_many()
            .col_expr(
                logical_sessions::Column::Phase,
                sea_orm::sea_query::Expr::value(norte_code_wire::Phase::Idle.to_string()),
            )
            .filter(logical_sessions::Column::Phase.eq(norte_code_wire::Phase::Running.to_string()))
            .exec(&self.db)
            .await
            .map_err(Fault::from)?;
        Ok(usize::try_from(result.rows_affected).unwrap_or(usize::MAX))
    }
}

pub(super) fn logical_row(
    session: StoredSession,
) -> std::result::Result<logical_sessions::ActiveModel, Fault> {
    let data = encode(&session, "stored session")?;
    Ok(logical_sessions::ActiveModel {
        key: Set(session.key),
        norte: Set(session.norte.to_string()),
        title: Set(session.title),
        provider: Set(session.provider),
        model: Set(session.model),
        created_at: Set(session.created_at.to_rfc3339()),
        phase: Set(session.phase.to_string()),
        stats: Set(encode(&session.stats, "session stats")?),
        data: Set(data),
    })
}

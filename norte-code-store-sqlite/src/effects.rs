//! Durable tool effect intents and confirmations in SQLite.
use super::{
    CallId, EffectLog, Fault, PendingEffect, Result, SessionId, SqliteStore, Utc, async_trait,
};
use crate::entity::effects;
use sea_orm::sea_query::OnConflict;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, Set};

#[async_trait]
impl EffectLog for SqliteStore {
    async fn unfinished_effects(&self) -> Result<Vec<PendingEffect>> {
        let rows = effects::Entity::find()
            .filter(effects::Column::Status.eq(effects::EffectStatus::Intent))
            .order_by_asc(effects::Column::UpdatedAt)
            .all(&self.db)
            .await
            .map_err(Fault::from)?;
        rows.into_iter()
            .map(|row| {
                Ok(PendingEffect {
                    session: row.session.parse()?,
                    call_id: row.call_id.parse()?,
                    tool: row.tool,
                })
            })
            .collect()
    }

    async fn effect_started(
        &self,
        session: SessionId,
        call_id: CallId,
        tool: &str,
        epoch: &str,
    ) -> Result<()> {
        let model = effects::ActiveModel {
            session: Set(session.to_string()),
            call_id: Set(call_id.to_string()),
            tool: Set(tool.to_owned()),
            status: Set(effects::EffectStatus::Intent),
            epoch: Set(epoch.to_owned()),
            is_error: Set(None),
            updated_at: Set(Utc::now().to_rfc3339()),
        };
        let result = effects::Entity::insert(model)
            .on_conflict(
                OnConflict::columns([effects::Column::Session, effects::Column::CallId])
                    .update_columns([
                        effects::Column::Tool,
                        effects::Column::Status,
                        effects::Column::Epoch,
                        effects::Column::IsError,
                        effects::Column::UpdatedAt,
                    ])
                    .to_owned(),
            )
            .exec(&self.db)
            .await;
        match result {
            // The row already holds these values, which is not a failure.
            Ok(_) | Err(sea_orm::DbErr::RecordNotInserted) => Ok(()),
            Err(error) => Err(Fault::from(error).into()),
        }
    }

    async fn effect_finished(
        &self,
        session: SessionId,
        call_id: CallId,
        is_error: bool,
    ) -> Result<()> {
        effects::Entity::update_many()
            .col_expr(
                effects::Column::Status,
                sea_orm::sea_query::Expr::value(effects::EffectStatus::Done),
            )
            .col_expr(
                effects::Column::IsError,
                sea_orm::sea_query::Expr::value(is_error),
            )
            .col_expr(
                effects::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(Utc::now().to_rfc3339()),
            )
            .filter(effects::Column::Session.eq(session.to_string()))
            .filter(effects::Column::CallId.eq(call_id.to_string()))
            .exec(&self.db)
            .await
            .map(|_| ())
            .map_err(|error| norte::Error::from(Fault::from(error)))
    }
}

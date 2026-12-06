//! The cost ledger, the request telemetry, the client-facing session list and
//! the housekeeping around it, and the effect journal.
//!
//! They share one `impl SessionDirectory` block because a Rust trait is
//! implemented for a type once, and the trait is one: splitting the methods
//! into a block per module would be several implementations of the same trait.

use super::{
    BlobId, CallId, CostRecord, Error, Fault, PendingEffect, RequestQuerySql, RequestRecord,
    RequestStatus, Result, SessionDirectory, SessionId, SqliteStore, StoredSession, Utc, assets,
    async_trait, decode, encode, request_columns, rust_u64, sqlite_u64,
};
use crate::entity::{costs, effects, logical_sessions, requests, session_compactions};
use sea_orm::sea_query::OnConflict;
use sea_orm::{
    ColumnTrait, ConnectionTrait, EntityTrait, FromQueryResult, QueryFilter, QueryOrder, Set,
    Statement,
};

/// Converts a stored row into the record a caller reads.
fn request_record(row: requests::Model) -> Result<RequestRecord> {
    let token =
        |value: Option<i64>, what: &str| value.map(|value| rust_u64(value, what)).transpose();
    let status = RequestStatus::parse(&row.status, &row.id)?;
    Ok(RequestRecord {
        id: row.id,
        session: row.session,
        norte_session: row.norte_session,
        turn: rust_u64(row.turn, "request turn")?,
        provider: row.provider,
        model: row.model,
        endpoint: row.endpoint,
        started_at: parse_time(&row.started_at, "request started_at")?,
        duration_ms: rust_u64(row.duration_ms, "request duration")?,
        first_token_ms: token(row.first_token_ms, "first token")?,
        first_text_ms: token(row.first_text_ms, "first text")?,
        last_token_ms: token(row.last_token_ms, "last token")?,
        http_status: u16::try_from(row.http_status.unwrap_or_default())
            .ok()
            .filter(|_| row.http_status.is_some()),
        retry_count: u32::try_from(row.retry_count.unwrap_or_default())
            .ok()
            .filter(|_| row.retry_count.is_some()),
        stream_chunk_count: token(row.stream_chunk_count, "stream chunk count")?,
        max_inter_chunk_gap_ms: token(row.max_inter_chunk_gap_ms, "maximum stream gap")?,
        resolved_model: row.resolved_model,
        input_tokens: token(row.input_tokens, "input tokens")?,
        output_tokens: token(row.output_tokens, "output tokens")?,
        reasoning_tokens: token(row.reasoning_tokens, "reasoning tokens")?,
        cache_read_tokens: token(row.cache_read_tokens, "cache read tokens")?,
        cache_write_tokens: token(row.cache_write_tokens, "cache write tokens")?,
        estimated_input_tokens: token(row.estimated_input_tokens, "estimated input tokens")?,
        cache_hit: row.cache_hit,
        tool_calls: decode(&row.tool_calls, "request tool calls")?,
        reasoning: row.reasoning,
        sandbox: row.sandbox,
        sandbox_network: row.sandbox_network,
        params: decode(&row.params, "request params")?,
        extensions: decode(&row.extensions, "request extensions")?,
        metadata: decode(&row.metadata, "request metadata")?,
        cost_usd: row.cost_usd,
        finish_reason: row.finish_reason,
        status,
        error: row.error,
        error_kind: row.error_kind,
        retry_after_ms: token(row.retry_after_ms, "retry after")?,
    })
}

/// Reads an RFC 3339 column.
fn parse_time(text: &str, what: &str) -> std::result::Result<chrono::DateTime<Utc>, Fault> {
    text.parse()
        .map_err(|error: chrono::ParseError| Fault::Corrupt {
            what: what.to_owned(),
            reason: error.to_string(),
        })
}

impl SqliteStore {
    async fn requests_filtered(
        &self,
        session: Option<String>,
        since: Option<String>,
    ) -> Result<Vec<RequestRecord>> {
        let mut query = requests::Entity::find();
        if let Some(session) = session {
            query = query.filter(requests::Column::Session.eq(session));
        }
        if let Some(since) = since {
            query = query.filter(requests::Column::StartedAt.gte(since));
        }
        let rows = query
            .order_by_asc(requests::Column::StartedAt)
            .order_by_asc(requests::Column::Id)
            .all(&self.db)
            .await
            .map_err(Fault::from)?;
        rows.into_iter().map(request_record).collect()
    }
}

#[async_trait]
#[allow(clippy::too_many_lines)]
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
            let data = encode(&session, "stored session")?;
            logical_sessions::Entity::insert(logical_sessions::ActiveModel {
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

    async fn blob_size(&self, id: BlobId) -> Result<Option<u64>> {
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Sqlite,
                "SELECT length(bytes) AS size FROM blobs WHERE id = ?1",
                [id.to_string().into()],
            ))
            .await
            .map_err(Fault::from)?;
        row.map(|row| {
            let size = row.try_get::<i64>("", "size").map_err(Fault::from)?;
            Ok(u64::try_from(size).unwrap_or(0))
        })
        .transpose()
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
            .filter(
                logical_sessions::Column::Phase.eq(norte_code_wire::Phase::Streaming.to_string()),
            )
            .exec(&self.db)
            .await
            .map_err(Fault::from)?;
        Ok(usize::try_from(result.rows_affected).unwrap_or(usize::MAX))
    }

    async fn requests(&self, session: Option<&str>) -> Result<Vec<RequestRecord>> {
        self.requests_filtered(session.map(str::to_owned), None)
            .await
    }

    async fn requests_since(&self, since: Option<&str>) -> Result<Vec<RequestRecord>> {
        self.requests_filtered(None, since.map(str::to_owned)).await
    }

    async fn requests_query(
        &self,
        query: &norte_code_wire::request_query::RequestQuery,
    ) -> Result<Vec<RequestRecord>> {
        query
            .validate()
            .map_err(|error| Error::Other(error.to_string()))?;
        let (where_, values) = query.where_clause();
        let (page, page_values) = query.page_clause();
        let sql = format!(
            "SELECT {} FROM requests{where_}{}{page}",
            request_columns(),
            query.order_clause()
        );
        let mut bound: Vec<sea_orm::Value> = values.into_iter().map(sea_orm::Value::from).collect();
        bound.extend(
            page_values
                .into_iter()
                .map(|value| sea_orm::Value::from(i64::try_from(value).unwrap_or(i64::MAX))),
        );
        let rows = self
            .db
            .query_all_raw(Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Sqlite,
                &sql,
                bound,
            ))
            .await
            .map_err(Fault::from)?;
        rows.into_iter()
            .map(|row| {
                let model = requests::Model::from_query_result(&row, "").map_err(Fault::from)?;
                request_record(model)
            })
            .collect()
    }

    async fn record_cost(&self, record: &CostRecord) -> Result<()> {
        let model = costs::ActiveModel {
            session: Set(record.session.clone()),
            request_index: Set(sqlite_u64(record.index)),
            turn: Set(sqlite_u64(record.turn)),
            model: Set(record.model.clone()),
            input_tokens: Set(record.input_tokens.map(sqlite_u64)),
            output_tokens: Set(record.output_tokens.map(sqlite_u64)),
            reasoning_tokens: Set(record.reasoning_tokens.map(sqlite_u64)),
            cache_read_tokens: Set(record.cache_read_tokens.map(sqlite_u64)),
            cache_write_tokens: Set(record.cache_write_tokens.map(sqlite_u64)),
            cost_usd: Set(record.cost_usd),
            recorded_at: Set(record.recorded_at.to_rfc3339()),
        };
        costs::Entity::insert(model)
            .on_conflict(
                OnConflict::columns([costs::Column::Session, costs::Column::RequestIndex])
                    .update_columns([
                        costs::Column::Turn,
                        costs::Column::Model,
                        costs::Column::InputTokens,
                        costs::Column::OutputTokens,
                        costs::Column::ReasoningTokens,
                        costs::Column::CacheReadTokens,
                        costs::Column::CacheWriteTokens,
                        costs::Column::CostUsd,
                        costs::Column::RecordedAt,
                    ])
                    .to_owned(),
            )
            .exec(&self.db)
            .await
            .map_err(Fault::from)?;
        Ok(())
    }

    async fn costs(&self, session: Option<&str>) -> Result<Vec<CostRecord>> {
        let mut query = costs::Entity::find();
        if let Some(session) = session {
            query = query
                .filter(costs::Column::Session.eq(session))
                .order_by_asc(costs::Column::RecordedAt)
                .order_by_asc(costs::Column::RequestIndex);
        } else {
            query = query
                .order_by_asc(costs::Column::RecordedAt)
                .order_by_asc(costs::Column::Session)
                .order_by_asc(costs::Column::RequestIndex);
        }
        let rows = query.all(&self.db).await.map_err(Fault::from)?;
        rows.into_iter()
            .map(|row| {
                let token = |value: Option<i64>, what: &str| {
                    value.map(|value| rust_u64(value, what)).transpose()
                };
                Ok(CostRecord {
                    session: row.session,
                    turn: rust_u64(row.turn, "cost turn")?,
                    index: rust_u64(row.request_index, "cost request index")?,
                    model: row.model,
                    input_tokens: token(row.input_tokens, "input tokens")?,
                    output_tokens: token(row.output_tokens, "output tokens")?,
                    reasoning_tokens: token(row.reasoning_tokens, "reasoning tokens")?,
                    cache_read_tokens: token(row.cache_read_tokens, "cache read tokens")?,
                    cache_write_tokens: token(row.cache_write_tokens, "cache write tokens")?,
                    cost_usd: row.cost_usd,
                    recorded_at: parse_time(&row.recorded_at, "cost record")?,
                })
            })
            .collect()
    }

    async fn record_request(&self, record: &RequestRecord) -> Result<()> {
        let model = requests::ActiveModel {
            id: Set(record.id.clone()),
            session: Set(record.session.clone()),
            norte_session: Set(record.norte_session.clone()),
            turn: Set(sqlite_u64(record.turn)),
            provider: Set(record.provider.clone()),
            model: Set(record.model.clone()),
            endpoint: Set(record.endpoint.clone()),
            started_at: Set(record.started_at.to_rfc3339()),
            duration_ms: Set(sqlite_u64(record.duration_ms)),
            first_token_ms: Set(record.first_token_ms.map(sqlite_u64)),
            first_text_ms: Set(record.first_text_ms.map(sqlite_u64)),
            last_token_ms: Set(record.last_token_ms.map(sqlite_u64)),
            http_status: Set(record.http_status.map(i64::from)),
            retry_count: Set(record.retry_count.map(i64::from)),
            stream_chunk_count: Set(record.stream_chunk_count.map(sqlite_u64)),
            max_inter_chunk_gap_ms: Set(record.max_inter_chunk_gap_ms.map(sqlite_u64)),
            resolved_model: Set(record.resolved_model.clone()),
            input_tokens: Set(record.input_tokens.map(sqlite_u64)),
            output_tokens: Set(record.output_tokens.map(sqlite_u64)),
            reasoning_tokens: Set(record.reasoning_tokens.map(sqlite_u64)),
            cache_read_tokens: Set(record.cache_read_tokens.map(sqlite_u64)),
            cache_write_tokens: Set(record.cache_write_tokens.map(sqlite_u64)),
            estimated_input_tokens: Set(record.estimated_input_tokens.map(sqlite_u64)),
            cache_hit: Set(record.cache_hit),
            tool_calls: Set(encode(&record.tool_calls, "request tool calls")?),
            reasoning: Set(record.reasoning.clone()),
            params: Set(encode(&record.params, "request params")?),
            extensions: Set(encode(&record.extensions, "request extensions")?),
            metadata: Set(encode(&record.metadata, "request metadata")?),
            cost_usd: Set(record.cost_usd),
            finish_reason: Set(record.finish_reason.clone()),
            status: Set(record.status.as_str().to_owned()),
            error: Set(record.error.clone()),
            error_kind: Set(record.error_kind.clone()),
            retry_after_ms: Set(record.retry_after_ms.map(sqlite_u64)),
            sandbox: Set(record.sandbox),
            sandbox_network: Set(record.sandbox_network),
        };
        let result = requests::Entity::insert(model)
            .on_conflict(
                OnConflict::column(requests::Column::Id)
                    .update_columns([
                        requests::Column::Session,
                        requests::Column::NorteSession,
                        requests::Column::Turn,
                        requests::Column::Provider,
                        requests::Column::Model,
                        requests::Column::Endpoint,
                        requests::Column::StartedAt,
                        requests::Column::DurationMs,
                        requests::Column::FirstTokenMs,
                        requests::Column::FirstTextMs,
                        requests::Column::LastTokenMs,
                        requests::Column::HttpStatus,
                        requests::Column::RetryCount,
                        requests::Column::StreamChunkCount,
                        requests::Column::MaxInterChunkGapMs,
                        requests::Column::ResolvedModel,
                        requests::Column::InputTokens,
                        requests::Column::OutputTokens,
                        requests::Column::ReasoningTokens,
                        requests::Column::CacheReadTokens,
                        requests::Column::CacheWriteTokens,
                        requests::Column::EstimatedInputTokens,
                        requests::Column::CacheHit,
                        requests::Column::ToolCalls,
                        requests::Column::Reasoning,
                        requests::Column::Params,
                        requests::Column::Extensions,
                        requests::Column::Metadata,
                        requests::Column::CostUsd,
                        requests::Column::FinishReason,
                        requests::Column::Status,
                        requests::Column::Error,
                        requests::Column::ErrorKind,
                        requests::Column::RetryAfterMs,
                        requests::Column::Sandbox,
                        requests::Column::SandboxNetwork,
                    ])
                    .to_owned(),
            )
            .exec(&self.db)
            .await;
        match result {
            // `INSERT .. ON CONFLICT .. UPDATE` reports no rows when the
            // update changes nothing, which is not a failure: the row is
            // already what was asked for.
            Ok(_) | Err(sea_orm::DbErr::RecordNotInserted) => Ok(()),
            Err(error) => Err(Fault::from(error).into()),
        }
    }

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

//! Provider request and cost ledgers on SQLite.
use super::{
    CostRecord, Error, Fault, RequestLedger, RequestQuerySql, RequestRecord, RequestStatus, Result,
    SqliteStore, Utc, async_trait, decode, encode, request_columns, rust_u64, sqlite_u64,
};
use crate::encode_text;
use crate::entity::{costs, requests};
use sea_orm::sea_query::OnConflict;
use sea_orm::{
    ColumnTrait, ConnectionTrait, EntityTrait, FromQueryResult, QueryFilter, QueryOrder, Set,
    Statement,
};

use std::str::FromStr;

/// Converts a stored row into the record a caller reads.
fn request_record(row: requests::Model) -> Result<RequestRecord> {
    let token =
        |value: Option<i64>, what: &str| value.map(|value| rust_u64(value, what)).transpose();
    let status = RequestStatus::from_str(&row.status).map_err(|error| {
        Error::from(Fault::Corrupt {
            what: format!("the status of {}", row.id),
            reason: error.to_string(),
        })
    })?;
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
        http_status: row
            .http_status
            .map(|n| {
                u16::try_from(n).map_err(|error| Fault::Corrupt {
                    what: "HTTP status".into(),
                    reason: error.to_string(),
                })
            })
            .transpose()?,
        retry_count: row
            .retry_count
            .map(|n| {
                u32::try_from(n).map_err(|error| Fault::Corrupt {
                    what: "retry count".into(),
                    reason: error.to_string(),
                })
            })
            .transpose()?,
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
        finish_reason: row
            .finish_reason
            .as_deref()
            .map(|text| decode(text, "finish reason"))
            .transpose()?,
        status,
        error: row.error,
        error_kind: row
            .error_kind
            .as_deref()
            .map(|text| decode(text, "error kind"))
            .transpose()?,
        retry_after_ms: token(row.retry_after_ms, "retry after")?,
    })
}

/// Reads an RFC 3339 column.
pub(super) fn parse_time(
    text: &str,
    what: &str,
) -> std::result::Result<chrono::DateTime<Utc>, Fault> {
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
impl RequestLedger for SqliteStore {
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
            finish_reason: Set(record.finish_reason.as_ref().map(encode_text).transpose()?),
            status: Set(record.status.to_string()),
            error: Set(record.error.clone()),
            error_kind: Set(record.error_kind.as_ref().map(encode_text).transpose()?),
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
}

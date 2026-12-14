//! Recording what a turn's requests cost and used.

use chrono::Utc;

use norte::domain::message::MessageOrigin;
use norte::id::SessionId;
use norte_code_core::costs::CostRecord;
use norte_code_core::request_record::{RequestRecord, RequestStatus};
use norte_code_wire::{SessionKey, Usage};

use super::context::TurnContext;
use crate::service::mapping::reported_cost;
use crate::service::{Service, Stats};

/// The metadata of a request row rebuilt from committed history.
#[derive(serde::Serialize)]
struct ReconstructedMetadata {
    source: &'static str,
    timestamp_is_reconstructed: bool,
}

/// Observations from an unsuccessful attempt with no matching committed origin.
pub(super) fn failed_usage(record: &RequestRecord) -> Option<Usage> {
    if !matches!(
        record.status,
        RequestStatus::Error | RequestStatus::Cancelled
    ) || (record.input_tokens.is_none()
        && record.output_tokens.is_none()
        && record.reasoning_tokens.is_none()
        && record.cache_read_tokens.is_none()
        && record.cache_write_tokens.is_none()
        && record.cost_usd.is_none())
    {
        return None;
    }
    Some(Usage {
        input_tokens: record.input_tokens,
        output_tokens: record.output_tokens,
        reasoning_tokens: record.reasoning_tokens,
        cache_read_tokens: record.cache_read_tokens,
        cache_write_tokens: record.cache_write_tokens,
        cost_usd: record.cost_usd,
        ..Usage::default()
    })
}

pub(super) fn accumulate_usage(stats: &mut Stats, usage: &Usage) {
    stats.requests = stats.requests.saturating_add(1);
    stats.input_tokens = stats
        .input_tokens
        .saturating_add(usage.input_tokens.unwrap_or(0));
    stats.output_tokens = stats
        .output_tokens
        .saturating_add(usage.output_tokens.unwrap_or(0));
    stats.cache_read_tokens = stats
        .cache_read_tokens
        .saturating_add(usage.cache_read_tokens.unwrap_or(0));
    stats.cache_write_tokens = stats
        .cache_write_tokens
        .saturating_add(usage.cache_write_tokens.unwrap_or(0));
}

impl Service {
    /// Only the end of an attempt proves that a dropped stream has no origin.
    pub(super) async fn settle_attempt(&self, ctx: &mut TurnContext<'_>) {
        let _ = self.settle(ctx).await;
        for record in std::mem::take(&mut ctx.stats.pending) {
            if record.status == RequestStatus::Cancelled {
                self.record_uncommitted(ctx.key, ctx.stats, &record).await;
            } else {
                ctx.stats.pending.push_back(record);
            }
        }
    }

    pub(super) async fn record_uncommitted(
        &self,
        key: &SessionKey,
        stats: &mut Stats,
        record: &RequestRecord,
    ) {
        if let Some(usage) = failed_usage(record) {
            let model = format!("{}/{}", record.provider, record.model);
            self.record_turn_usage(key, stats, model, &usage).await;
        }
        self.record_request(key, record).await;
    }

    /// Book one observed attempt without advancing history or context.
    pub(super) async fn record_turn_usage(
        &self,
        key: &SessionKey,
        stats: &mut Stats,
        model: String,
        usage: &Usage,
    ) {
        accumulate_usage(stats, usage);
        if let Some(cost) = usage.cost_usd {
            stats.cost += cost;
        } else {
            stats.unpriced = stats.unpriced.saturating_add(1);
        }
        let record = CostRecord {
            session: key.to_string(),
            turn: stats.turn,
            index: stats.requests,
            model,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            cost_usd: usage.cost_usd,
            recorded_at: Utc::now(),
        };
        if let Err(error) = self.ledger.record_cost(&record).await {
            tracing::warn!(session = %key, %error, "could not record request cost");
        }
    }

    /// Takes the requests the telemetry layer finished since the last look.
    pub(crate) fn telemetry_for(
        &self,
        key: &SessionKey,
        nid: SessionId,
    ) -> Vec<norte_code_core::request_record::RequestRecord> {
        let mut records = self.telemetry.take(nid);
        records.sort_by_key(|record| record.started_at);
        for record in &mut records {
            record.session = key.to_string();
        }
        records
    }

    pub(crate) async fn record_request(
        &self,
        key: &SessionKey,
        record: &norte_code_core::request_record::RequestRecord,
    ) {
        if let Err(error) = self.ledger.record_request(record).await {
            tracing::warn!(session = %key, %error, "could not record request telemetry");
        }
    }

    pub(super) fn request_from_usage(
        &self,
        key: &SessionKey,
        nid: SessionId,
        turn: u64,
        origin: &MessageOrigin,
    ) -> norte_code_core::request_record::RequestRecord {
        let usage = &origin.usage;
        norte_code_core::request_record::RequestRecord {
            id: origin.generation.to_string(),
            session: key.to_string(),
            norte_session: nid.to_string(),
            turn,
            provider: origin.model.provider.to_string(),
            model: origin.model.model.to_string(),
            endpoint: None,
            started_at: Utc::now(),
            duration_ms: 0,
            first_token_ms: None,
            first_text_ms: None,
            last_token_ms: None,
            http_status: None,
            retry_count: None,
            stream_chunk_count: None,
            max_inter_chunk_gap_ms: None,
            resolved_model: None,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            estimated_input_tokens: None,
            cache_hit: usage.cache_read_tokens.unwrap_or(0) > 0,
            tool_calls: Vec::new(),
            reasoning: None,
            sandbox: self.config().tools.confinement.sandbox.enabled,
            sandbox_network: self.config().tools.confinement.sandbox.network,
            params: serde_json::Value::Null,
            extensions: serde_json::Value::Null,
            metadata: serde_json::to_value(ReconstructedMetadata {
                source: "history",
                timestamp_is_reconstructed: true,
            })
            .unwrap_or_default(),
            cost_usd: reported_cost(usage),
            finish_reason: None,
            status: RequestStatus::Reconstructed,
            error: None,
            error_kind: None,
            retry_after_ms: None,
        }
    }
}

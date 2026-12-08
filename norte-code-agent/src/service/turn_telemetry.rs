//! Recording what a turn's requests cost and used.

use chrono::Utc;

use norte::domain::message::MessageOrigin;
use norte::id::SessionId;
use norte_code_protocol::request_record::RequestStatus;
use norte_code_wire::SessionKey;

use super::Service;
use super::mapping::reported_cost;

/// The metadata of a request row rebuilt from committed history.
#[derive(serde::Serialize)]
struct ReconstructedMetadata {
    source: &'static str,
    timestamp_is_reconstructed: bool,
}

impl Service {
    /// Takes the requests the telemetry layer finished since the last look.
    pub(super) fn telemetry_for(
        &self,
        key: &SessionKey,
        nid: SessionId,
    ) -> Vec<norte_code_protocol::request_record::RequestRecord> {
        let mut records = self.telemetry.take(nid);
        records.sort_by_key(|record| record.started_at);
        for record in &mut records {
            record.session = key.to_string();
        }
        records
    }

    pub(super) async fn record_request(
        &self,
        key: &SessionKey,
        record: &norte_code_protocol::request_record::RequestRecord,
    ) {
        if let Err(error) = self.directory.record_request(record).await {
            tracing::warn!(session = %key, %error, "could not record request telemetry");
        }
    }

    pub(super) fn request_from_usage(
        &self,
        key: &SessionKey,
        nid: SessionId,
        turn: u64,
        origin: &MessageOrigin,
    ) -> norte_code_protocol::request_record::RequestRecord {
        let usage = &origin.usage;
        norte_code_protocol::request_record::RequestRecord {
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

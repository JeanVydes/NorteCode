//! Accounts for the model request that produced a compaction summary.

use norte::Message;
use norte_code_wire::SessionKey;

use super::super::CostRecord;
use super::super::mapping::reported_cost;
use super::{Service, ServiceError};

impl Service {
    /// The cost the summary of a compaction reported.
    pub(super) async fn record_summary_usage(
        &self,
        key: &SessionKey,
        scratch: norte::SessionId,
        turn: u64,
        message: &Message,
    ) -> Result<(), ServiceError> {
        let Some(origin) = &message.origin else {
            return Ok(());
        };
        for record in self.telemetry_for(key, scratch) {
            self.record_request(key, &record).await;
        }
        let cost = reported_cost(&origin.usage);
        let index = {
            self.sessions.require_mut(key, |record| {
                record.durable.accounting.requests =
                    record.durable.accounting.requests.saturating_add(1);
                record.durable.accounting.cost += cost.unwrap_or(0.0);
                if cost.is_none() {
                    record.durable.accounting.unpriced =
                        record.durable.accounting.unpriced.saturating_add(1);
                }
                record.durable.accounting.input_tokens = record
                    .durable
                    .accounting
                    .input_tokens
                    .saturating_add(origin.usage.input_tokens.unwrap_or(0));
                record.durable.accounting.output_tokens = record
                    .durable
                    .accounting
                    .output_tokens
                    .saturating_add(origin.usage.output_tokens.unwrap_or(0));
                // The summary request is a request like any other, so its prompt
                // cache counts with the session's. It was the one counter this path
                // did not carry, and the two paths that write the record have to
                // agree or the session's cache share depends on which ran last.
                record.durable.accounting.cache_read_tokens = record
                    .durable
                    .accounting
                    .cache_read_tokens
                    .saturating_add(origin.usage.cache_read_tokens.unwrap_or(0));
                record.durable.accounting.cache_write_tokens = record
                    .durable
                    .accounting
                    .cache_write_tokens
                    .saturating_add(origin.usage.cache_write_tokens.unwrap_or(0));
                record.durable.accounting.requests
            })?
        };
        let ledger = CostRecord {
            session: key.to_string(),
            turn,
            index,
            model: origin.model.to_string(),
            input_tokens: origin.usage.input_tokens,
            output_tokens: origin.usage.output_tokens,
            reasoning_tokens: origin.usage.reasoning_tokens,
            cache_read_tokens: origin.usage.cache_read_tokens,
            cache_write_tokens: origin.usage.cache_write_tokens,
            cost_usd: cost,
            recorded_at: chrono::Utc::now(),
        };
        self.ledger.record_cost(&ledger).await?;
        self.persist(key).await?;
        Ok(())
    }
}

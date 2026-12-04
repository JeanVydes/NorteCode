//! Telemetry rolled up per session, for the sessions page.
//!
//! The fleet telemetry report carries the session id on every record, so the
//! page can show each session's usage without a request per row.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use norte_code_wire::{RequestStatus, TelemetryRecord};

/// Telemetry rollups shared by the sessions and telemetry views.
pub(crate) type SharedUsage = Arc<BTreeMap<String, SessionUsage>>;

/// What one session spent across its reported requests.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub(crate) struct SessionUsage {
    /// Requests reported for the session.
    pub(crate) requests: u64,
    /// Prompt tokens.
    pub(crate) input: u64,
    /// Answer tokens.
    pub(crate) output: u64,
    /// Prompt tokens served from a cache.
    pub(crate) cache_read: u64,
    /// Tool calls made by the model.
    pub(crate) tools: u64,
    /// Distinct turns the requests belong to.
    pub(crate) turns: BTreeSet<u64>,
    /// Requests per model id, most used first.
    pub(crate) models: BTreeMap<String, u64>,
    /// Failed requests.
    pub(crate) errors: u64,
    /// Cancelled requests.
    pub(crate) cancelled: u64,
    /// Total request time in milliseconds.
    pub(crate) duration_ms: u64,
    /// Provider-reported spend in USD, when any was reported.
    pub(crate) cost: f64,
    /// Whether any record reported a cost.
    pub(crate) has_cost: bool,
}

impl SessionUsage {
    /// Prompt tokens served from cache, as a percentage of prompt tokens.
    pub(crate) fn cache_rate(&self) -> f64 {
        if self.input == 0 {
            return 0.0;
        }
        #[allow(clippy::cast_precision_loss)]
        let rate = self.cache_read as f64 / self.input as f64 * 100.0;
        rate.clamp(0.0, 100.0)
    }

    /// The most used models, up to `limit`.
    pub(crate) fn top_models(&self, limit: usize) -> Vec<(&str, u64)> {
        let mut models: Vec<(&str, u64)> = self
            .models
            .iter()
            .map(|(model, count)| (model.as_str(), *count))
            .collect();
        models.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(right.0)));
        models.truncate(limit);
        models
    }
}

/// Folds one request row into a session's usage. Only the row-based path
/// uses it now: the page reads the server's buckets.
#[cfg_attr(not(test), allow(dead_code))]
fn add(usage: &mut SessionUsage, record: &TelemetryRecord) {
    usage.requests = usage.requests.saturating_add(1);
    // A rebuilt row counts its tokens but not its time: no provider call took it.
    let rebuilt = matches!(record.status, RequestStatus::Reconstructed);
    usage.input = usage.input.saturating_add(record.input_tokens.unwrap_or(0));
    usage.output = usage
        .output
        .saturating_add(record.output_tokens.unwrap_or(0));
    usage.cache_read = usage
        .cache_read
        .saturating_add(record.cache_read_tokens.unwrap_or(0));
    usage.tools = usage
        .tools
        .saturating_add(u64::try_from(record.tool_calls.len()).unwrap_or(u64::MAX));
    usage.turns.insert(record.turn);
    let model_count = usage.models.entry(record.model.clone()).or_default();
    *model_count = model_count.saturating_add(1);
    match record.status {
        RequestStatus::Error => usage.errors = usage.errors.saturating_add(1),
        RequestStatus::Cancelled => usage.cancelled = usage.cancelled.saturating_add(1),
        RequestStatus::Ok | RequestStatus::Reconstructed => {}
    }
    if rebuilt {
        return;
    }
    usage.duration_ms = usage.duration_ms.saturating_add(record.duration_ms);
    if let Some(cost) = record.cost_usd {
        usage.cost += cost;
        usage.has_cost = true;
    }
}

/// Group every record by session in one pass; the sessions page uses this to
/// enrich its rows without rescanning the report for each session.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn by_session(records: &[TelemetryRecord]) -> BTreeMap<String, SessionUsage> {
    let mut grouped = BTreeMap::new();
    for record in records {
        add(grouped.entry(record.session.clone()).or_default(), record);
    }
    grouped
}

/// The same rollup built from the overview's session buckets.
///
/// The server already grouped the rows per session, so the interface does not
/// walk request rows again: it reads the totals each bucket carries.
pub(crate) fn shared_by_buckets(buckets: &[norte_code_wire::Bucket]) -> SharedUsage {
    let mut usage = BTreeMap::new();
    for bucket in buckets {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let duration_ms = bucket
            .dist
            .get("duration_ms")
            .map_or(0, |dist| dist.sum as u64);
        let entry = SessionUsage {
            requests: bucket.requests,
            input: bucket.input_tokens,
            output: bucket.output_tokens,
            cache_read: bucket.cache_read_tokens,
            tools: bucket.tools,
            turns: (0..bucket.turns).collect(),
            models: BTreeMap::from([(bucket.key.clone(), bucket.requests)]),
            errors: bucket.errors,
            cancelled: bucket.cancelled,
            duration_ms,
            cost: bucket.cost_usd,
            has_cost: bucket.cost_reported > 0,
        };
        usage.insert(bucket.key.clone(), entry);
    }
    Arc::new(usage)
}

#[cfg(test)]
#[path = "session_stats_tests.rs"]
mod tests;

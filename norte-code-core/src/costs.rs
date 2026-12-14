//! The cost ledger.
//!
//! Norte Code never prices anything: the only dollar figure is the one the
//! provider reports in a response's usage payload. The ledger stores one row
//! per model request, with the reported cost or nothing.
//!
//! The types here are plain data: the `SQLite` store persists them, the service
//! records them from Norte's committed history, and the CLI prints rollups.
//! Numeric USD totals are only meaningful when [`CostSummary::usd_measurable`]
//! is true, which means every request in the summary reported a cost.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// One model request, as the provider reported it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CostRecord {
    /// The logical session key.
    pub session: String,
    /// The turn the request belonged to.
    pub turn: u64,
    /// The request's index within the session, starting at one.
    pub index: u64,
    /// The `provider/model` that was asked.
    pub model: String,
    /// Input tokens the provider reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    /// Output tokens the provider reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    /// Reasoning tokens, counted inside `output_tokens`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    /// Tokens read from the provider's cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    /// Tokens written to the provider's cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    /// The cost the provider reported, or `None` when it reported none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// When Norte Code recorded the row.
    pub recorded_at: DateTime<Utc>,
}

/// A rollup of zero or more requests.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CostSummary {
    /// Requests in the summary.
    pub requests: u64,
    /// Input tokens, summed over what providers reported.
    pub input_tokens: u64,
    /// Output tokens, summed over what providers reported.
    pub output_tokens: u64,
    /// Reasoning tokens, counted inside `output_tokens`.
    pub reasoning_tokens: u64,
    /// Cache-read tokens.
    pub cache_read_tokens: u64,
    /// Cache-write tokens.
    pub cache_write_tokens: u64,
    /// Provider-reported cost, summed.
    pub reported_cost_usd: f64,
    /// Requests whose payload carried no cost.
    pub not_reported: u64,
}

impl CostSummary {
    /// Adds one request to the summary.
    pub fn add(&mut self, record: &CostRecord) {
        self.count_request();
        self.add_usage(record);
    }

    /// Counts one request, without what it cost.
    ///
    /// A request that reported no usage still counts.
    pub fn count_request(&mut self) {
        self.requests = self.requests.saturating_add(1);
    }

    /// Adds what a request cost, without counting it again.
    pub fn add_usage(&mut self, record: &CostRecord) {
        self.input_tokens = self
            .input_tokens
            .saturating_add(record.input_tokens.unwrap_or(0));
        self.output_tokens = self
            .output_tokens
            .saturating_add(record.output_tokens.unwrap_or(0));
        self.reasoning_tokens = self
            .reasoning_tokens
            .saturating_add(record.reasoning_tokens.unwrap_or(0));
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(record.cache_read_tokens.unwrap_or(0));
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(record.cache_write_tokens.unwrap_or(0));
        if let Some(cost) = record.cost_usd {
            self.reported_cost_usd += cost;
        } else {
            self.not_reported = self.not_reported.saturating_add(1);
        }
    }

    /// Adds another summary to this one.
    pub fn merge(&mut self, other: &Self) {
        self.requests = self.requests.saturating_add(other.requests);
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(other.reasoning_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(other.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(other.cache_write_tokens);
        self.reported_cost_usd += other.reported_cost_usd;
        self.not_reported = self.not_reported.saturating_add(other.not_reported);
    }

    /// Input plus output tokens. Reasoning is already part of the output count.
    #[must_use]
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }

    /// Whether a USD total is complete: every request reported a cost.
    #[must_use]
    pub fn usd_measurable(&self) -> bool {
        self.not_reported == 0
    }
}

/// Sums an iterator of records.
pub fn summarize<'a>(records: impl IntoIterator<Item = &'a CostRecord>) -> CostSummary {
    let mut summary = CostSummary::default();
    for record in records {
        summary.add(record);
    }
    summary
}

/// Rolls records up by session key.
#[must_use]
pub fn by_session(records: &[CostRecord]) -> BTreeMap<String, CostSummary> {
    let mut groups: BTreeMap<String, CostSummary> = BTreeMap::new();
    for record in records {
        groups
            .entry(record.session.clone())
            .or_default()
            .add(record);
    }
    groups
}

/// Rolls records up by `(session, turn)`, which is one user message.
#[must_use]
pub fn by_turn(records: &[CostRecord]) -> BTreeMap<(String, u64), CostSummary> {
    let mut groups: BTreeMap<(String, u64), CostSummary> = BTreeMap::new();
    for record in records {
        groups
            .entry((record.session.clone(), record.turn))
            .or_default()
            .add(record);
    }
    groups
}

/// Rolls records up by UTC day (`YYYY-MM-DD`).
#[must_use]
pub fn by_day(records: &[CostRecord]) -> BTreeMap<String, CostSummary> {
    let mut groups: BTreeMap<String, CostSummary> = BTreeMap::new();
    for record in records {
        groups
            .entry(record.recorded_at.format("%Y-%m-%d").to_string())
            .or_default()
            .add(record);
    }
    groups
}

#[cfg(test)]
#[path = "../tests/unit/costs.rs"]
mod tests;

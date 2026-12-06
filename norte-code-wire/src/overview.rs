//! The computed telemetry an overview carries.
//!
//! The interface used to receive every request row and compute its own
//! charts, rankings and totals from them. With thousands of rows that payload
//! stopped arriving at all, and every consumer had to re-derive the same
//! numbers. Here the service computes once and the interface only decides what
//! to show.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// How far back an overview looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryWindow {
    /// The last hour.
    LastHour,
    /// The last day.
    LastDay,
    /// The last week.
    #[default]
    LastWeek,
    /// The last 30 days.
    Last30Days,
    /// Everything the store has.
    All,
}

impl TelemetryWindow {
    /// The window's length in seconds, or `None` for everything.
    #[must_use]
    pub const fn seconds(self) -> Option<i64> {
        match self {
            Self::LastHour => Some(3_600),
            Self::LastDay => Some(86_400),
            Self::LastWeek => Some(7 * 86_400),
            Self::Last30Days => Some(30 * 86_400),
            Self::All => None,
        }
    }

    /// The word a query string and a caption use.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::LastHour => "1h",
            Self::LastDay => "24h",
            Self::LastWeek => "7d",
            Self::Last30Days => "30d",
            Self::All => "all",
        }
    }

    /// The next window in the selector's order.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::LastHour => Self::LastDay,
            Self::LastDay => Self::LastWeek,
            Self::LastWeek => Self::Last30Days,
            Self::Last30Days => Self::All,
            Self::All => Self::LastHour,
        }
    }

    /// Reads the word a query string carries; an unknown word is the default.
    #[must_use]
    pub fn parse(word: &str) -> Self {
        match word {
            "1h" => Self::LastHour,
            "24h" => Self::LastDay,
            "30d" => Self::Last30Days,
            "all" => Self::All,
            _ => Self::LastWeek,
        }
    }
}

/// One distribution: what `n` samples of a metric were.
///
/// An empty metric is absent from the map rather than present with zeros: a
// First token that never arrived has no mean, and `0` would be a lie.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Dist {
    /// How many samples went in.
    pub n: u64,
    /// Arithmetic mean.
    pub mean: f64,
    /// Median (p50).
    pub median: f64,
    /// 90th percentile.
    pub p90: f64,
    /// 99th percentile.
    pub p99: f64,
    /// Smallest sample.
    pub min: f64,
    /// Largest sample.
    pub max: f64,
    /// Sum of the samples.
    pub sum: f64,
}

/// Number of rows that reported each token counter, including explicit zeros.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageCoverage {
    /// Rows with a provider input-token count.
    pub input: u64,
    /// Rows with a provider output-token count.
    pub output: u64,
    /// Rows with a provider reasoning-token count.
    pub reasoning: u64,
    /// Rows with a provider cache-read count.
    pub cache_read: u64,
    /// Rows with a provider cache-write count.
    pub cache_write: u64,
    /// Rows with the local estimated input count.
    pub estimated_input: u64,
}

/// Everything measured over a set of requests.
///
/// Request counters and token totals cover every row. Missing token counters
/// contribute zero to totals; `usage_coverage` reports how many rows supplied
/// each count. `dist` contains reported values from `ok` rows only, so its
/// sample count can be lower than `ok`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Bucket {
    /// What the bucket is: `all`, a provider, `provider/model`, a session id or
    /// a time bucket like `2026-12-04T08`.
    pub key: String,
    /// Requests in the set, any status.
    pub requests: u64,
    /// Requests the provider answered.
    pub ok: u64,
    /// Requests that ended in an error.
    pub errors: u64,
    /// Requests the caller stopped.
    pub cancelled: u64,
    /// Rows rebuilt from a message's usage, with no measured latency.
    pub reconstructed: u64,
    /// Requests refused with a rate limit.
    pub rate_limited: u64,
    /// Retries performed.
    pub retries: u64,
    /// Requests served at least partly from a cache.
    pub cache_hits: u64,
    /// Distinct turns and sessions behind the numbers.
    pub turns: u64,
    /// Distinct sessions.
    pub sessions: u64,
    /// Tool calls the model made.
    pub tools: u64,
    /// Prompt tokens, as the providers reported them.
    pub input_tokens: u64,
    /// Answer tokens.
    pub output_tokens: u64,
    /// Prompt tokens served from a provider cache.
    pub cache_read_tokens: u64,
    /// Prompt tokens written to a provider cache.
    pub cache_write_tokens: u64,
    /// Reasoning tokens, counted inside `output_tokens`.
    pub reasoning_tokens: u64,
    /// Cost the providers reported, in USD.
    pub cost_usd: f64,
    /// Requests whose cost the provider reported.
    pub cost_reported: u64,
    /// Requests with no cost at all.
    pub unpriced: u64,
    /// First request in the set.
    pub first: Option<String>,
    /// Last request in the set.
    pub last: Option<String>,
    /// One distribution per metric, by the names documented in
    /// [`METRIC_NAMES`].
    pub dist: BTreeMap<String, Dist>,
    /// Rows that reported each token counter. Explicit zeroes count as reported.
    #[serde(default)]
    pub usage_coverage: UsageCoverage,
}

/// The metrics every bucket carries when they have samples.
///
/// The names are stable: a consumer reads `ttft_ms` and gets the time to first
/// output in milliseconds, whatever grouping it asked for.
pub const METRIC_NAMES: &[&str] = &[
    // Per-request token counts.
    "input",
    "cache_read",
    "output",
    "reasoning",
    "cache_write",
    "estimated_input",
    "uncached_input",
    // Ratios, in percent. Cache and token ratios are per request, not weighted
    // by the request's token volume.
    "cache_hit_pct",
    "output_input_pct",
    "reasoning_output_pct",
    "ttft_duration_pct",
    // Throughput. Prefill includes cached input; decode includes all reported
    // output tokens, including reasoning when it is part of output usage.
    "decode_tps",
    "prefill_tps",
    "total_tps",
    // Latency, in milliseconds.
    "duration_ms",
    "ttft_ms",
    "first_text_ms",
    "last_token_ms",
    "chunks",
    "ms_per_chunk_post_ttft",
    "max_gap_ms",
];

/// One time bucket of the chart series.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SeriesBucket {
    /// The bucket's start, as an RFC 3339 prefix (`2026-12-04T08`).
    pub bucket: String,
    /// Requests in it.
    pub requests: u64,
    /// Prompt tokens.
    pub input: u64,
    /// Answer tokens.
    pub output: u64,
    /// Prompt tokens from cache.
    pub cache_read: u64,
    /// Cost the providers reported.
    pub cost: f64,
    /// Requests in this bucket whose cost the provider reported.
    #[serde(default)]
    pub cost_reported: u64,
    /// Requests in this bucket with no cost at all: `cost` leaves them out.
    #[serde(default)]
    pub unpriced: u64,
    /// Mean TTFT for successful requests with both TTFT and duration measured.
    pub ttft_avg_ms: f64,
    /// Requests in the paired latency sample set.
    pub ttft_n: u64,
    /// Mean duration for the same paired latency sample set as `ttft_avg_ms`.
    pub duration_avg_ms: f64,
    /// Requests in the paired latency sample set.
    pub duration_n: u64,
    /// Rows that reported each token counter. Explicit zeroes count as reported.
    #[serde(default)]
    pub usage_coverage: UsageCoverage,
}

/// One recent request, trimmed to what a list and a detail panel show.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RequestSummary {
    /// The request id.
    pub id: String,
    /// The session it belongs to.
    pub session: String,
    /// The turn inside that session.
    pub turn: u64,
    /// The provider id.
    pub provider: String,
    /// The model id.
    pub model: String,
    /// The model the response named, when it differs.
    pub resolved_model: Option<String>,
    /// When it started.
    pub started_at: String,
    /// How long it took.
    pub duration_ms: u64,
    /// Time to the first output.
    pub first_token_ms: Option<u64>,
    /// Time to the first visible text.
    pub first_text_ms: Option<u64>,
    /// Prompt tokens.
    pub input_tokens: Option<u64>,
    /// Answer tokens.
    pub output_tokens: Option<u64>,
    /// Prompt tokens from cache.
    pub cache_read_tokens: Option<u64>,
    /// Cost the provider reported.
    pub cost_usd: Option<f64>,
    /// How it ended.
    pub status: String,
    /// Stream events observed.
    pub chunks: Option<u64>,
    /// Longest gap between them.
    pub max_gap_ms: Option<u64>,
    /// Tool calls it made.
    pub tool_calls: Vec<String>,
}

/// The computed telemetry one window holds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TelemetryOverview {
    /// The window it covers, as its label.
    pub window: String,
    /// When it was computed.
    pub generated_at: String,
    /// First and last request in it.
    pub first: Option<String>,
    /// The last request in it.
    pub last: Option<String>,
    /// Everything in the window.
    pub summary: Bucket,
    /// The chart series, per interval.
    pub hourly: Vec<SeriesBucket>,
    /// The same series, one bucket per day.
    pub daily: Vec<SeriesBucket>,
    /// One bucket per provider.
    pub providers: Vec<Bucket>,
    /// One bucket per `provider/model`.
    pub models: Vec<Bucket>,
    /// One bucket per session.
    pub sessions: Vec<Bucket>,
    /// The newest requests, oldest first among themselves.
    pub recent: Vec<RequestSummary>,
    /// Whether older requests were left out of `recent`.
    pub recent_truncated: bool,
}

impl TelemetryOverview {
    /// The newest requests first, which is how a list shows them.
    #[must_use]
    pub fn recent_newest_first(&self) -> Vec<&RequestSummary> {
        self.recent.iter().rev().collect()
    }
}
